//! FFI bridge exposing Norito/Connect helpers for the mobile SDKs and bridge targets.
#![deny(unsafe_op_in_unsafe_fn)]
#![allow(clippy::missing_safety_doc)]

#[cfg(test)]
use core::ffi::c_void;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs::{File, OpenOptions},
    io::{Read as _, Seek as _, SeekFrom, Write as _},
    num::{NonZeroU32, NonZeroU64},
    path::PathBuf,
    ptr, slice,
    str::FromStr as _,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose as b64gp};
use blake3::hash as blake3_hash;
use iroha_core::privacy_profiles::{
    compiled_privacy_profile_catalog_v1, validate_local_privacy_compiled_profile_catalog_archive_v1,
};
use iroha_core::zk::{
    confidential_v2, kagemusha_artifact_source_v4, kagemusha_artifact_v4, kagemusha_finality,
    kagemusha_v2,
};
use iroha_crypto::{
    Algorithm, EcdsaSecp256k1Sha256, Error as CryptoError, Hash, KeyGenOption, KeyPair, PrivateKey,
    PublicKey, RamLfeBackend, RamLfeVerificationMode, Signature,
    kex::KeyExchangeScheme,
    sm::{Sm2PrivateKey, Sm2PublicKey, Sm2Signature},
};
use iroha_data_model::offline;
use iroha_data_model::{
    ChainId,
    account::{
        AccountId,
        address::{AccountAddress, AccountAddressError, ChainDiscriminantGuard},
    },
    asset::id::{AssetBalanceScope, AssetDefinitionId, AssetId},
    confidential::{CONFIDENTIAL_ENCRYPTED_PAYLOAD_V1, ConfidentialEncryptedPayload},
    da::manifest::DaManifestV1,
    domain::DomainId,
    governance::types::AtWindow,
    identifier::{IdentifierResolutionReceipt, IdentifierResolutionReceiptPayload},
    isi::{
        InstructionBox, RemoveAssetKeyValue, RemoveKeyValue, SetAssetKeyValue, SetKeyValue,
        decode_instruction_from_pair, framed_instruction_payload,
        governance::{
            CastPlainBallot, CastZkBallot, EnactReferendum, FinalizeReferendum,
            PersistCouncilForEpoch, ProposeDeployContract, VotingMode,
        },
        identifier::ClaimIdentifier,
        mint_burn::{Burn, Mint},
        transfer::Transfer,
        zk,
    },
    metadata::Metadata,
    name::Name,
    nexus::DataSpaceId,
    offline::{
        KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2,
        KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_ARCHIVE_BYTES_V2 as KAGEMUSHA_PEER_MAX_V2,
        KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_ARCHIVE_BYTES_V4 as KAGEMUSHA_PEER_MAX_V4,
        KAGEMUSHA_RECURSIVE_SPEND_TOPUP_PROVENANCE_MAX_BYTES_V4 as KAGEMUSHA_PROVENANCE_MAX_V4,
        KAGEMUSHA_TOPUP_FINALITY_ANCHOR_MAX_BYTES_V2 as KAGEMUSHA_ANCHOR_MAX_V2,
        KAGEMUSHA_TOPUP_FINALITY_PROOF_MAX_BYTES_V2 as KAGEMUSHA_FINALITY_PROOF_MAX_V2,
        KAGEMUSHA_TOPUP_FINALITY_ROSTER_ARTIFACT_MAX_BYTES_V2 as KAGEMUSHA_ROSTER_MAX_V2,
        KagemushaAuthenticatedReleaseV4, KagemushaConfidentialMerklePathV2,
        KagemushaDeviceSignatureV2, KagemushaNoteMembershipWitnessV2,
        KagemushaPastaCycleArtifactKindV4, KagemushaPastaCycleParityV1,
        KagemushaReceiverAcknowledgementPayloadV2, KagemushaReceiverAcknowledgementV2,
        KagemushaRecipientPaymentRequestSigningPayloadV2, KagemushaRecipientPaymentRequestV2,
        KagemushaRecursiveSpendArtifactBindingV4, KagemushaRecursiveSpendArtifactManifestV4,
        KagemushaRecursiveSpendBranchClaimV2, KagemushaRecursiveSpendBundleV4,
        KagemushaRecursiveSpendInitRequestV4, KagemushaRecursiveSpendInitResultV4,
        KagemushaRecursiveSpendPeerPaymentV4, KagemushaRecursiveSpendPromotedReleaseV4,
        KagemushaRecursiveSpendPublicStatementV4, KagemushaRecursiveSpendRedeemBuildResultV4,
        KagemushaRecursiveSpendSplitResultV4, KagemushaRecursiveSpendTopUpAnchorV4,
        KagemushaRecursiveSpendTopUpFinalityEvidenceV4, KagemushaRecursiveSpendTopUpProvenanceV4,
        KagemushaRecursiveSpendTopUpUnsignedV4, KagemushaRecursiveSpendVerifyResultV4,
        KagemushaRequestAuthorizationV2, KagemushaScaledAmountV2,
        KagemushaSpendableNoteDescriptorV2, KagemushaTopUpFinalityProofV2,
        KagemushaTopUpFinalityRosterArtifactV2,
    },
    privacy::{
        PRIVACY_BRIDGE_ABI_VERSION_V1, PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES_V1,
        PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1,
        PrivacyCompiledProfileCatalogArchiveValidationStatusV1, PrivacyCompiledProfileCatalogV1,
        PrivacyExact12FixtureBundleValidationStatusV1, PrivacyProtocolIdV1,
        privacy_exact12_fixture_bundle_bytes_v1, validate_privacy_exact12_fixture_bundle_v1,
    },
    proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    ram_lfe::RamLfeReceiptAttestation,
    ram_lfe::{RamLfeExecutionReceiptPayload, RamLfeProgramId},
    rwa::RwaId,
    smart_contract::manifest::ContractManifest,
    transaction::{
        Executable, FeePaymentIntent, SignedTransaction, TransactionSubmissionReceipt,
        signed::TransactionBuilder,
    },
};
use iroha_executor_data_model::isi::multisig::{MultisigRegister, MultisigSpec};
use iroha_primitives::{json::Json, numeric::Quantity};
use iroha_torii_shared::{
    connect as proto, connect_sdk, offline_api,
    validation_fee_api::{
        VALIDATION_FEE_POLICY_PROOF_MAX_RESPONSE_BYTES, VALIDATION_FEE_POLICY_PROOF_VERSION_V1,
        ValidationFeeCurrentPolicyProofRequestV1, ValidationFeeCurrentPolicyProofV1,
    },
};
use iroha_version::codec::{DecodeVersioned as _, EncodeVersioned as _};
use ivm::{AccelerationConfig, BackendRuntimeStatus};
use libc::{c_char, c_int, c_uchar, c_ulong, free, malloc};
use norito::json::{Map as JsonMap, Value as JsonValue};
use norito::{NoritoDeserialize, NoritoSerialize, decode_from_bytes};
use sha2::{Digest as _, Sha256};
use sorafs_car::{
    ChunkStore, ChunkStoreError, InMemoryPayload, PorProof, build_plan_from_da_manifest,
    local_fetch::{
        self, LocalFetchError, LocalFetchOptions, LocalFetchResult, LocalProviderInput,
        ProviderMetadataInput, RangeCapabilityInput, StreamBudgetInput, TelemetryEntryInput,
        TransportHintInput,
    },
};
use sorafs_manifest::{
    ORDERBOOK_OWNER_ACCOUNT_MAX_BYTES_V1, OrderCancelReasonV1, OrderSideV1, OrderTierV1,
    OrderbookOrderCancelFieldsV1, OrderbookOrderRequestFieldsV1, OrderbookPayloadSigningError,
    OrderbookSettlementReceiptFieldsV1, OrderbookValidationPayloadKindV1, ValidationContextFieldV1,
    ValidationOutcomeV1, XorQuantity, build_signed_orderbook_order_cancel_bytes_ed25519_v1,
    build_signed_orderbook_order_request_bytes_ed25519_v1,
    build_signed_orderbook_settlement_receipt_bytes_ed25519_v1, derive_orderbook_order_id_v1,
    reference_ffi as sorafs_reference_ffi, sign_orderbook_payload_bytes_ed25519_v1,
};
use sorafs_reference_ffi as sorafs_ffi;
use zeroize::{Zeroize, Zeroizing};

#[cfg(all(
    feature = "kagemusha-candidate-evidence-lab",
    target_os = "ios",
    not(target_abi = "sim")
))]
mod kagemusha_candidate_apple;
#[cfg(all(feature = "kagemusha-candidate-evidence-lab", unix))]
mod kagemusha_candidate_scenario;
#[cfg(all(feature = "kagemusha-candidate-evidence-lab", unix))]
pub use kagemusha_candidate_scenario::validate_kagemusha_candidate_scenario_directory_v1;
mod proof_attachment_json;

#[cfg(test)]
use iroha_data_model::{
    nexus::LANE_PRIVACY_MAX_MERKLE_DEPTH_V1,
    proof::{PROOF_BOX_MAX_ENCODED_BYTES_V1, VERIFYING_KEY_ID_MAX_FIELD_BYTES},
};
use proof_attachment_json::parse_proof_attachment_from_json_bytes;
#[cfg(test)]
use proof_attachment_json::{
    PROOF_ATTACHMENT_JSON_MAX_BASE64_BYTES_V1, decode_canonical_bounded_base64,
    proof_attachment_json_length_is_valid,
};
#[cfg(test)]
const BRIDGE_SOURCE_FOR_TESTS: &str = include_str!("lib.rs");
#[cfg(test)]
const BRIDGE_HEADER_FOR_TESTS: &str = include_str!("../include/connect_norito_bridge.h");
#[cfg(any(
    test,
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
use proof_attachment_json::{
    PROOF_ATTACHMENT_JSON_MAX_BYTES_V1, parse_proof_attachment_from_json_slice,
};

const CONNECT_NORITO_BRIDGE_ABI_VERSION: u32 = PRIVACY_BRIDGE_ABI_VERSION_V1;
// Increment whenever any NativeSignerBridge JNI method descriptor changes.
// The bridge-wide ABI number alone cannot distinguish two ABI-21 artifacts
// whose JVM calling conventions differ.
const NATIVE_SIGNER_JNI_CONTRACT_REVISION: u32 = 1;
const KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES: usize = 256 * 1024 * 1024;
const KAGEMUSHA_CANONICAL_TOTAL_ALLOCATION_MULTIPLIER: usize = 4;
const KAGEMUSHA_CANONICAL_FIXED_ALLOCATION_ALLOWANCE: usize = 64 * 1024;
#[doc = "Restores Norito's conservative 32-fold allocation ceiling for schemas with\nnested, semantically bounded collections.\n\nThose cardinality checks run after reconstruction, so a flat allowance\ncannot safely replace the frame-scaled part of the generic decoder budget."]
const KAGEMUSHA_CANONICAL_STRUCTURAL_EXTRA_ALLOCATION_MULTIPLIER: usize = 28;
const KAGEMUSHA_CANONICAL_MAX_NESTING_DEPTH: usize = 64;
const DETACHED_TRANSACTION_SCAFFOLD_MAX_BYTES: usize = 16 * 1024 * 1024;
const DETACHED_TRANSACTION_JSON_MAX_BYTES: usize = 16 * 1024 * 1024;
const SORAFS_ORDERBOOK_SIDE_BID: u32 = 1;
const SORAFS_ORDERBOOK_SIDE_ASK: u32 = 2;
const SORAFS_ORDERBOOK_TIER_HOT: u32 = 1;
const SORAFS_ORDERBOOK_TIER_WARM: u32 = 2;
const SORAFS_ORDERBOOK_TIER_ARCHIVE: u32 = 3;
const SORAFS_ORDERBOOK_CANCEL_REASON_OWNER_REQUESTED: u32 = 1;
const SORAFS_ORDERBOOK_CANCEL_REASON_EXPIRED: u32 = 2;
const SORAFS_ORDERBOOK_CANCEL_REASON_GOVERNANCE: u32 = 3;
const SORAFS_ORDERBOOK_CANCEL_REASON_REPLACED: u32 = 4;
const SORAFS_REFERENCE_PDP_KIND_COMMITMENT: u32 = 1;
const SORAFS_REFERENCE_PDP_KIND_CHALLENGE: u32 = 2;
const SORAFS_REFERENCE_PDP_KIND_PROOF: u32 = 3;

/// Payload/label descriptor used by the SoraFS governance head-chain C ABI.
pub type ConnectNoritoSorafsReferenceInput = sorafs_reference_ffi::SorafsReferenceFfiInput;
/// Typed payload descriptor used by the SoraFS fixture-bundle C ABI.
pub type ConnectNoritoSorafsReferenceBundlePayload =
    sorafs_reference_ffi::SorafsReferenceFfiBundlePayload;
/// Maximum governance DAG block descriptors accepted by the bridge.
pub const CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_MAX_BLOCKS_V1: u32 = 64;
/// Exact byte length of every first-release Governance DAG CID.
pub const CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_CID_BYTES_V1: u32 = 32;
/// Maximum aggregate SoraFS reference input bytes accepted by the bridge.
pub const CONNECT_NORITO_SORAFS_REFERENCE_MAX_INPUT_BYTES_V1: u32 = 67108864;
/// Maximum UTF-8 SoraFS reference label bytes accepted by the bridge.
pub const CONNECT_NORITO_SORAFS_REFERENCE_MAX_LABEL_BYTES_V1: u32 = 1024;
/// Maximum payload count accepted by the SoraFS fixture-bundle bridge.
pub const CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_MAX_PAYLOADS_V1: u32 = 64;
/// Maximum aggregate payload and label bytes accepted by a fixture-bundle call.
pub const CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_MAX_TOTAL_BYTES_V1: u32 = 67108864;

const _: () = assert!(
    CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_MAX_BLOCKS_V1
        == sorafs_ffi::SORAFS_REFERENCE_GOVERNANCE_DAG_MAX_BLOCKS_V1
);
const _: () = assert!(
    CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_CID_BYTES_V1
        == sorafs_ffi::SORAFS_REFERENCE_GOVERNANCE_DAG_CID_BYTES_V1
);
const _: () = assert!(
    CONNECT_NORITO_SORAFS_REFERENCE_MAX_INPUT_BYTES_V1
        == sorafs_ffi::SORAFS_REFERENCE_FFI_MAX_INPUT_BYTES_V1
);
const _: () = assert!(
    CONNECT_NORITO_SORAFS_REFERENCE_MAX_LABEL_BYTES_V1
        == sorafs_ffi::SORAFS_REFERENCE_FFI_MAX_LABEL_BYTES_V1
);
const _: () = assert!(
    CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_MAX_PAYLOADS_V1
        == sorafs_ffi::SORAFS_REFERENCE_FFI_MAX_BUNDLE_PAYLOADS_V1
);
const _: () = assert!(
    CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_MAX_TOTAL_BYTES_V1
        == sorafs_ffi::SORAFS_REFERENCE_FFI_MAX_BUNDLE_TOTAL_BYTES_V1
);

const ERR_NULL_PTR: c_int = -1;
const ERR_UTF8: c_int = -2;
const ERR_CHAIN_ID_PARSE: c_int = -3;
const ERR_AUTHORITY_PARSE: c_int = -4;
const ERR_ASSET_DEFINITION_PARSE: c_int = -5;
const ERR_DESTINATION_PARSE: c_int = -6;
const ERR_QUANTITY_PARSE: c_int = -7;
const ERR_INVALID_TTL: c_int = -8;
const ERR_PRIVATE_KEY_PARSE: c_int = -9;
const ERR_ALLOC: c_int = -10;
const ERR_HASH_OUT_LEN: c_int = -11;
const ERR_BUFFER_TOO_SMALL: c_int = -12;
const ERR_SM2_DERIVE: c_int = -13;
const ERR_INVALID_NOTE_COMMITMENT: c_int = -14;
const ERR_CONFIDENTIAL_PAYLOAD: c_int = -15;
const ERR_SM2_VERIFY: c_int = -16;
const ERR_SM2_PARSE: c_int = -17;
const ERR_PROOF_ATTACHMENT: c_int = -18;
const ERR_INVALID_NULLIFIERS: c_int = -19;
const ERR_INVALID_ROOT_HINT: c_int = -20;
const ERR_UNSUPPORTED_ALGORITHM: c_int = -21;
const ERR_SECP_PARSE: c_int = -22;
const ERR_SECP_SIGN: c_int = -23;
const ERR_SECP_VERIFY: c_int = -24;
const ERR_METADATA_TARGET: c_int = -25;
const ERR_METADATA_KEY: c_int = -26;
const ERR_METADATA_VALUE: c_int = -27;
const ERR_GOVERNANCE: c_int = -28;
const ERR_HEX: c_int = -29;
const ERR_ACCOUNT_LIST: c_int = -30;
const ERR_INVALID_NONCE: c_int = -31;
const ERR_TRANSACTION_SIGN: c_int = -32;
const ERR_SM2_SIGN: c_int = -33;
const ERR_FEE_PAYMENT: c_int = -34;
const ERR_FETCH_PLAN_JSON: c_int = -100;
const ERR_FETCH_PROVIDERS_JSON: c_int = -101;
const ERR_FETCH_OPTIONS_JSON: c_int = -102;
const ERR_FETCH_NO_PROVIDERS: c_int = -103;
const ERR_FETCH_DUPLICATE_PROVIDER: c_int = -104;
const ERR_FETCH_PROVIDER_PATH_MISSING: c_int = -105;
const ERR_FETCH_PROVIDER_PATH_NOT_FILE: c_int = -106;
const ERR_FETCH_INVALID_MAX_CONCURRENT: c_int = -107;
const ERR_FETCH_INVALID_WEIGHT: c_int = -108;
const ERR_FETCH_SCOREBOARD_METADATA: c_int = -109;
const ERR_FETCH_SCOREBOARD_EXCLUDED: c_int = -110;
const ERR_FETCH_SCOREBOARD_BUILD: c_int = -111;
const ERR_FETCH_EXECUTION: c_int = -112;
const ERR_FETCH_UNKNOWN_CHUNKER: c_int = -113;
const ERR_SORAFS_REFERENCE: c_int = -114;
const ERR_ACCOUNT_ADDRESS: c_int = -200;
const ERR_ASSET_ID_PARSE: c_int = -301;
const ERR_JSON_SERIALIZE: c_int = -304;
const ERR_KAGEMUSHA_PROVE: c_int = -311;
const ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE: c_int = -316;
const ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_ARTIFACT: c_int = -317;
const ERR_KAGEMUSHA_BUSY: c_int = -318;
const ERR_DA_PROOF_SUMMARY: c_int = -401;
const ERR_MULTISIG_SPEC: c_int = -402;
const ERR_VERIFYING_KEY_ID: c_int = -403;
const ERR_ZK_ASSET_MODE: c_int = -404;
const ERR_CONNECT_ENCODE: c_int = -405;
const ERR_IDENTIFIER_RECEIPT: c_int = -406;
const ERR_CONNECT_KEYPAIR: c_int = -407;
const ERR_ACCOUNT_ONBOARDING_BODY: c_int = -408;
const ERR_ALIAS_INSTRUCTION: c_int = -409;
const ERR_DETACHED_TRANSACTION_SCAFFOLD: c_int = -501;
const ERR_DETACHED_TRANSACTION_SIGNATURE: c_int = -502;
const ERR_CANONICAL_JSON: c_int = -503;
const ERR_VALIDATION_FEE_POLICY_PROOF: c_int = -504;

#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
enum BridgeError {
    NullPtr,
    Utf8,
    ChainId,
    Authority,
    AssetDefinition,
    Destination,
    Quantity,
    InvalidTtl,
    InvalidNonce,
    PrivateKey,
    Alloc,
    HashOutBuffer,
    InvalidNoteCommitment,
    ConfidentialPayload,
    ProofAttachment,
    InvalidNullifiers,
    InvalidRootHint,
    AssetId,
    JsonSerialize,
    KagemushaProve,
    KagemushaRecursiveSpendV4Unavailable,
    KagemushaRecursiveSpendV4Artifact,
    KagemushaBusy,
    UnsupportedAlgorithm,
    MetadataTarget,
    MetadataKey,
    MetadataValue,
    Governance,
    Hex,
    AccountList,
    MultisigSpec,
    IdentifierReceipt,
    VerifyingKeyId,
    ZkAssetMode,
    SecpParse,
    SecpSign,
    SecpVerify,
    TransactionSign,
    FeePayment,
    ConnectKeypair,
    AccountOnboardingBody,
    AliasInstruction,
    DetachedTransactionScaffold,
    DetachedTransactionSignature,
    CanonicalJson,
    ValidationFeePolicyProof,
}

use BridgeError::{
    AliasInstruction as AliasInstructionError,
    DetachedTransactionScaffold as DetachedScaffoldError,
    DetachedTransactionSignature as DetachedSignatureError, Governance as GovernanceError,
    IdentifierReceipt as IdentifierReceiptError, KagemushaProve as KagemushaProofError,
    KagemushaRecursiveSpendV4Artifact as KagemushaArtifactError,
    KagemushaRecursiveSpendV4Unavailable as KagemushaUnavailableError, NullPtr as NullPointerError,
    ValidationFeePolicyProof as ValidationFeeProofError,
};

impl BridgeError {
    const fn code(self) -> c_int {
        match self {
            NullPointerError => ERR_NULL_PTR,
            BridgeError::Utf8 => ERR_UTF8,
            BridgeError::ChainId => ERR_CHAIN_ID_PARSE,
            BridgeError::Authority => ERR_AUTHORITY_PARSE,
            BridgeError::AssetDefinition => ERR_ASSET_DEFINITION_PARSE,
            BridgeError::Destination => ERR_DESTINATION_PARSE,
            BridgeError::Quantity => ERR_QUANTITY_PARSE,
            BridgeError::InvalidTtl => ERR_INVALID_TTL,
            BridgeError::InvalidNonce => ERR_INVALID_NONCE,
            BridgeError::PrivateKey => ERR_PRIVATE_KEY_PARSE,
            BridgeError::Alloc => ERR_ALLOC,
            BridgeError::HashOutBuffer => ERR_HASH_OUT_LEN,
            BridgeError::InvalidNoteCommitment => ERR_INVALID_NOTE_COMMITMENT,
            BridgeError::ConfidentialPayload => ERR_CONFIDENTIAL_PAYLOAD,
            BridgeError::ProofAttachment => ERR_PROOF_ATTACHMENT,
            BridgeError::InvalidNullifiers => ERR_INVALID_NULLIFIERS,
            BridgeError::InvalidRootHint => ERR_INVALID_ROOT_HINT,
            BridgeError::AssetId => ERR_ASSET_ID_PARSE,
            BridgeError::JsonSerialize => ERR_JSON_SERIALIZE,
            KagemushaProofError => ERR_KAGEMUSHA_PROVE,
            KagemushaUnavailableError => ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE,
            KagemushaArtifactError => ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_ARTIFACT,
            BridgeError::KagemushaBusy => ERR_KAGEMUSHA_BUSY,
            BridgeError::UnsupportedAlgorithm => ERR_UNSUPPORTED_ALGORITHM,
            BridgeError::MetadataTarget => ERR_METADATA_TARGET,
            BridgeError::MetadataKey => ERR_METADATA_KEY,
            BridgeError::MetadataValue => ERR_METADATA_VALUE,
            GovernanceError => ERR_GOVERNANCE,
            BridgeError::Hex => ERR_HEX,
            BridgeError::AccountList => ERR_ACCOUNT_LIST,
            BridgeError::MultisigSpec => ERR_MULTISIG_SPEC,
            IdentifierReceiptError => ERR_IDENTIFIER_RECEIPT,
            BridgeError::VerifyingKeyId => ERR_VERIFYING_KEY_ID,
            BridgeError::ZkAssetMode => ERR_ZK_ASSET_MODE,
            BridgeError::SecpParse => ERR_SECP_PARSE,
            BridgeError::SecpSign => ERR_SECP_SIGN,
            BridgeError::SecpVerify => ERR_SECP_VERIFY,
            BridgeError::TransactionSign => ERR_TRANSACTION_SIGN,
            BridgeError::FeePayment => ERR_FEE_PAYMENT,
            BridgeError::ConnectKeypair => ERR_CONNECT_KEYPAIR,
            BridgeError::AccountOnboardingBody => ERR_ACCOUNT_ONBOARDING_BODY,
            AliasInstructionError => ERR_ALIAS_INSTRUCTION,
            DetachedScaffoldError => ERR_DETACHED_TRANSACTION_SCAFFOLD,
            DetachedSignatureError => ERR_DETACHED_TRANSACTION_SIGNATURE,
            BridgeError::CanonicalJson => ERR_CANONICAL_JSON,
            ValidationFeeProofError => ERR_VALIDATION_FEE_POLICY_PROOF,
        }
    }
}

type BridgeResult<T> = Result<T, BridgeError>;

#[doc = "Stack reserved for one ABI-21 Kagemusha artifact/proof execution boundary.\n\nMobile callers enter the bridge on Swift- and ART-owned threads whose stack\nsize is outside Rust's control. Keep the resource-heavy authenticated\nartifact parsing and Halo2 lifecycle execution on a Rust-owned stack so a\ncaller's executor stack cannot determine whether offline cash succeeds."]
const KAGEMUSHA_RECURSIVE_SPEND_WORKER_STACK_BYTES_V4: usize = 64 * 1024 * 1024;

#[doc = "Process-wide permit for the parsed-artifact and Halo2 lifecycle boundary.\n\nA single authenticated prover already owns both Pasta parameter sets and\nproving keys. Allowing two mobile callers to parse and prove concurrently\nwould multiply that release-sized heap even when each individual operation\nstays within its budget. The permit carries no mutable protocol state, so a\nworker panic must not poison future offline-cash operations."]
static KAGEMUSHA_RECURSIVE_SPEND_LIFECYCLE_PERMIT_V4: OnceLock<Mutex<()>> = OnceLock::new();

fn kagemusha_recursive_spend_lifecycle_permit_v4() -> &'static Mutex<()> {
    KAGEMUSHA_RECURSIVE_SPEND_LIFECYCLE_PERMIT_V4.get_or_init(|| Mutex::new(()))
}

fn run_kagemusha_recursive_spend_worker_v4<T, F>(
    thread_name: &'static str,
    boundary_error: BridgeError,
    work: F,
) -> BridgeResult<T>
where
    T: Send,
    F: FnOnce() -> BridgeResult<T> + Send,
{
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .name(thread_name.to_owned())
            .stack_size(KAGEMUSHA_RECURSIVE_SPEND_WORKER_STACK_BYTES_V4)
            .spawn_scoped(scope, move || {
                let _permit = kagemusha_recursive_spend_lifecycle_permit_v4()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                work()
            })
            .map_err(|_| boundary_error)?;
        worker.join().map_err(|_| boundary_error)?
    })
}

#[doc = "Return the current native bridge C ABI version.\n\nClients that resolve symbols dynamically must check this before calling other\nentrypoints; stale bridge artifacts can otherwise crash before Rust receives\nenough arguments to validate the call."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_bridge_abi_version() -> u32 {
    CONNECT_NORITO_BRIDGE_ABI_VERSION
}

fn native_signer_jni_contract_revision() -> u32 {
    NATIVE_SIGNER_JNI_CONTRACT_REVISION
}

fn account_address_error_fields(err: &AccountAddressError) -> Option<JsonMap> {
    use AccountAddressError::*;

    let mut fields = JsonMap::new();
    match err {
        UnsupportedAlgorithm(algorithm) => {
            fields.insert("algorithm".into(), JsonValue::from(algorithm.to_string()));
        }
        KeyPayloadTooLong(len) => {
            fields.insert("length".into(), JsonValue::from(u64::from(*len)));
        }
        InvalidHeaderVersion(value) => {
            fields.insert("value".into(), JsonValue::from(u64::from(*value)));
        }
        InvalidNormVersion(value) => {
            fields.insert("value".into(), JsonValue::from(u64::from(*value)));
        }
        InvalidDomainLabel(label) => {
            fields.insert("label".into(), JsonValue::from(label.to_string()));
        }
        UnexpectedNetworkPrefix { expected, found } => {
            fields.insert("expected".into(), JsonValue::from(u64::from(*expected)));
            fields.insert("found".into(), JsonValue::from(u64::from(*found)));
        }
        UnknownAddressClass(value) | UnknownControllerTag(value) => {
            fields.insert("value".into(), JsonValue::from(u64::from(*value)));
        }
        UnknownCurve(value) => {
            fields.insert("value".into(), JsonValue::from(u64::from(*value)));
        }
        InvalidI105Char(ch) => {
            fields.insert("char".into(), JsonValue::from(ch.to_string()));
        }
        MultisigMemberOverflow(count) => {
            fields.insert("count".into(), JsonValue::from(*count as u64));
        }
        InvalidMultisigPolicy(policy) => {
            fields.insert("policy_error".into(), JsonValue::from(policy.to_string()));
        }
        _ => {}
    }

    if fields.is_empty() {
        None
    } else {
        Some(fields)
    }
}

fn encode_account_address_error(err: AccountAddressError) -> Vec<u8> {
    let mut map = JsonMap::new();
    map.insert("code".into(), JsonValue::from(err.code_str()));
    map.insert("message".into(), JsonValue::from(err.to_string()));
    if let Some(fields) = account_address_error_fields(&err) {
        map.insert("fields".into(), JsonValue::Object(fields));
    }
    norito::json::to_vec(&JsonValue::Object(map))
        .unwrap_or_else(|_| b"{\"code\":\"ERR_ADDRESS_PARSE\"}".to_vec())
}

fn write_account_address_error(
    err: AccountAddressError,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    if !out_ptr.is_null() {
        unsafe { *out_ptr = ptr::null_mut() };
    }
    if !out_len.is_null() {
        unsafe { *out_len = 0 };
    }
    if out_ptr.is_null() || out_len.is_null() {
        return ERR_ACCOUNT_ADDRESS;
    }
    let payload = encode_account_address_error(err);
    match unsafe { write_bytes(out_ptr, out_len, &payload) } {
        Ok(()) => ERR_ACCOUNT_ADDRESS,
        Err(code) => code,
    }
}

unsafe fn read_string_bridge(ptr: *const c_char, len: c_ulong) -> BridgeResult<String> {
    if ptr.is_null() {
        return Err(NullPointerError);
    }
    let slice = unsafe { slice::from_raw_parts(ptr as *const u8, len as usize) };
    let s = std::str::from_utf8(slice).map_err(|_| BridgeError::Utf8)?;
    Ok(s.to_owned())
}

unsafe fn copy_bytes_to_heap(bytes: &[u8]) -> Result<*mut c_uchar, c_int> {
    if bytes.is_empty() {
        return Ok(ptr::null_mut());
    }
    let allocation = unsafe { malloc(bytes.len()) }.cast::<c_uchar>();
    if allocation.is_null() {
        return Err(ERR_ALLOC);
    }
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), allocation, bytes.len()) };
    Ok(allocation)
}

unsafe fn write_bytes(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    bytes: &[u8],
) -> Result<(), c_int> {
    if out_ptr.is_null() || out_len.is_null() {
        return Err(ERR_NULL_PTR);
    }
    let allocation = unsafe { copy_bytes_to_heap(bytes)? };
    unsafe {
        *out_ptr = allocation;
        *out_len = bytes.len() as c_ulong;
    }
    Ok(())
}

unsafe fn write_bytes_usize(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut usize,
    bytes: &[u8],
) -> Result<(), c_int> {
    if out_ptr.is_null() || out_len.is_null() {
        return Err(ERR_NULL_PTR);
    }
    let allocation = unsafe { copy_bytes_to_heap(bytes)? };
    unsafe {
        *out_ptr = allocation;
        *out_len = bytes.len();
    }
    Ok(())
}

unsafe fn write_bytes_bridge(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    bytes: &[u8],
) -> BridgeResult<()> {
    unsafe { write_bytes(out_ptr, out_len, bytes) }.map_err(|code| match code {
        ERR_NULL_PTR => NullPointerError,
        ERR_ALLOC => BridgeError::Alloc,
        _ => BridgeError::Alloc,
    })
}

fn kagemusha_archive_out_of_bounds(len: usize) -> bool {
    len == 0 || len > KAGEMUSHA_NATIVE_ARCHIVE_MAX_BYTES
}

fn kagemusha_archive_out_of_bounds_for(len: usize, maximum: usize) -> bool {
    len == 0 || len > maximum
}

fn require_kagemusha_archive_bound(len: usize, maximum: usize) -> BridgeResult<()> {
    if kagemusha_archive_out_of_bounds_for(len, maximum) {
        Err(KagemushaProofError)
    } else {
        Ok(())
    }
}

unsafe fn read_kagemusha_archive_bytes_bounded(
    ptr: *const c_uchar,
    len: c_ulong,
    maximum: usize,
) -> BridgeResult<Vec<u8>> {
    if ptr.is_null() {
        return Err(NullPointerError);
    }
    let len: usize = len.try_into().map_err(|_| KagemushaProofError)?;
    require_kagemusha_archive_bound(len, maximum)?;
    unsafe { read_vec_bytes(ptr, len as c_ulong) }
}

unsafe fn read_kagemusha_archive(
    (ptr, len): BridgeBytesInput,
    maximum: usize,
) -> BridgeResult<Vec<u8>> {
    unsafe { read_kagemusha_archive_bytes_bounded(ptr, len, maximum) }
}

unsafe fn read_kagemusha_digest(
    input: BridgeBytesInput,
    invalid: BridgeError,
) -> BridgeResult<[u8; 32]> {
    unsafe { read_kagemusha_archive(input, 32) }?
        .try_into()
        .map_err(|_| invalid)
}

trait KagemushaSensitiveArchive {
    fn zeroize_sensitive(&mut self);
}

fn kagemusha_canonical_decode_limits_with_profile(
    encoded_len: usize,
    extra_encoded_allocation_multiplier: usize,
    fixed_allocation_allowance: usize,
) -> norito::DecodeLimits {
    // Every variable-length member must be represented in the exact
    // uncompressed canonical frame. These limits therefore scale from the
    // already capped archive. One fixed 64 KiB allowance covers decoded enum,
    // collection, and string bookkeeping whose size does not shrink in direct
    // proportion to a small payload. Fixed-depth proof schemas pass their
    // protocol-derived allowance. Schemas with nested collections whose
    // cardinality is validated after reconstruction restore Norito's generic
    // 32-fold frame-scaled ceiling through their explicit profile.
    norito::DecodeLimits::new(
        encoded_len,
        encoded_len,
        encoded_len.saturating_mul(2),
        encoded_len
            .saturating_mul(
                KAGEMUSHA_CANONICAL_TOTAL_ALLOCATION_MULTIPLIER
                    .saturating_add(extra_encoded_allocation_multiplier),
            )
            .saturating_add(fixed_allocation_allowance),
        KAGEMUSHA_CANONICAL_MAX_NESTING_DEPTH,
    )
}

fn kagemusha_canonical_decode_limits(encoded_len: usize) -> norito::DecodeLimits {
    kagemusha_canonical_decode_limits_with_profile(
        encoded_len,
        0,
        KAGEMUSHA_CANONICAL_FIXED_ALLOCATION_ALLOWANCE,
    )
}

/// Exact allocation profile for one canonical mobile/native archive schema.
/// There is intentionally no blanket implementation: adding a decoded schema
/// requires an explicit proof-depth or structural classification.
trait KagemushaCanonicalDecodeSchema {
    const EXTRA_ENCODED_ALLOCATION_MULTIPLIER: usize = 0;
    const FIXED_ALLOCATION_ALLOWANCE: usize;

    fn preflight_canonical_archive(_bytes: &[u8]) -> Result<(), norito::Error> {
        Ok(())
    }
}

macro_rules! impl_kagemusha_canonical_decode_schema {
    ($allowance:expr; $($ty:ty),+ $(,)?) => {
        $(
            impl KagemushaCanonicalDecodeSchema for $ty {
                const FIXED_ALLOCATION_ALLOWANCE: usize = $allowance;
            }
        )+
    };
}

macro_rules! impl_kagemusha_canonical_decode_profile {
    ($extra:expr, $allowance:expr; $($ty:ty),+ $(,)?) => {
        $(
            impl KagemushaCanonicalDecodeSchema for $ty {
                const EXTRA_ENCODED_ALLOCATION_MULTIPLIER: usize = $extra;
                const FIXED_ALLOCATION_ALLOWANCE: usize = $allowance;
            }
        )+
    };
}

impl_kagemusha_canonical_decode_schema!(
    KAGEMUSHA_CANONICAL_FIXED_ALLOCATION_ALLOWANCE;
    u8,
    Vec<u8>,
    Vec<u64>,
    proto::EnvelopeV1,
    KagemushaNoteOpeningV2,
    KagemushaNoteMembershipWitnessV2,
    KagemushaOutputMembershipPathsV4,
    KagemushaOutputMembershipFrontierV4,
    KagemushaRecipientOutputProverMaterialV2,
    KagemushaRequestAuthorizationPreparationV2,
    KagemushaRecursiveSpendRedemptionChangePrepareResultV4,
    KagemushaRecursiveSpendPeerSplitChangePrepareResultV4,
    KagemushaTopUpShieldBuildRequestV4,
    offline::KagemushaRecipientOutputDerivationRequestV2,
    KagemushaRecipientPaymentRequestSigningPayloadV2,
    KagemushaRecipientPaymentRequestV2,
    KagemushaReceiverAcknowledgementPayloadV2,
    KagemushaReceiverAcknowledgementV2,
    offline::KagemushaReceiverAcknowledgementVerifyResultV2,
    KagemushaRequestAuthorizationV2,
    KagemushaRecursiveSpendArtifactBindingV4,
    KagemushaRecursiveSpendBranchClaimV2,
    KagemushaRecursiveSpendTopUpAnchorV4,
    KagemushaRecursiveSpendVerifyResultV4,
    offline_api::OfflineActiveTransferVerifier,
    offline_api::OfflineAuthenticatedArtifactSet,
    offline_api::OfflineReadiness,
);

impl_kagemusha_canonical_decode_profile!(
    KAGEMUSHA_CANONICAL_STRUCTURAL_EXTRA_ALLOCATION_MULTIPLIER,
    KAGEMUSHA_CANONICAL_FIXED_ALLOCATION_ALLOWANCE;
    KagemushaRecursiveSpendInitLocalRequestV4,
    KagemushaRecursiveSpendArtifactManifestV4,
    offline::KagemushaRecursiveSpendCandidateV4,
    KagemushaRecursiveSpendPromotedReleaseV4,
    offline::KagemushaRecursiveSpendReleaseAttestationV4,
    offline::KagemushaRecursiveSpendReleasePolicyV1,
    KagemushaRecursiveSpendTopUpFinalityEvidenceV4,
    KagemushaRecursiveSpendTopUpProvenanceV4,
    KagemushaTopUpFinalityProofV2,
    KagemushaTopUpFinalityRosterArtifactV2,
    offline_api::OfflineOperationStatus,
    offline_api::OfflineRecipientReceiveOfferV2,
    offline_api::OfflineRecipientRegistrationLineage,
);

impl_kagemusha_canonical_decode_schema!(
    offline::KAGEMUSHA_TOPUP_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;
    offline::KagemushaRecursiveSpendTopUpRequestV4,
    KagemushaRecursiveSpendTopUpUnsignedV4,
);

impl_kagemusha_canonical_decode_schema!(
    offline::KAGEMUSHA_BUNDLE_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;
    KagemushaRecursiveSpendBundleV4,
);

impl_kagemusha_canonical_decode_schema!(
    offline::KAGEMUSHA_SINGLE_RECURSIVE_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;
    KagemushaRecursiveSpendRedemptionChangePrepareRequestV4,
    KagemushaRecursiveSpendRedeemLocalRequestV4,
    KagemushaRecursiveSpendInitResultV4,
    KagemushaRecursiveSpendPeerPaymentV4,
);

impl_kagemusha_canonical_decode_schema!(
    offline::KAGEMUSHA_SPLIT_RESULT_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;
    KagemushaRecursiveSpendSplitResultV4,
);

impl_kagemusha_canonical_decode_schema!(
    offline::KAGEMUSHA_PEER_SPLIT_PREPARE_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;
    KagemushaRecursiveSpendPeerSplitChangePrepareRequestV4,
);

impl_kagemusha_canonical_decode_schema!(
    offline::KAGEMUSHA_APPEND_LOCAL_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;
    KagemushaRecursiveSpendAppendLocalRequestV4,
);

impl_kagemusha_canonical_decode_schema!(
    offline::KAGEMUSHA_VERIFY_LOCAL_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;
    KagemushaRecursiveSpendVerifyLocalRequestV4,
);

impl KagemushaCanonicalDecodeSchema for offline::KagemushaRecursiveSpendRedeemRequestV4 {
    const EXTRA_ENCODED_ALLOCATION_MULTIPLIER: usize =
        offline::KAGEMUSHA_REDEEM_CANONICAL_DECODE_EXTRA_ALLOCATION_MULTIPLIER_V4;
    const FIXED_ALLOCATION_ALLOWANCE: usize =
        offline::KAGEMUSHA_REDEEM_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;

    fn preflight_canonical_archive(bytes: &[u8]) -> Result<(), norito::Error> {
        offline::preflight_kagemusha_redeem_request_archive_v4(bytes)
    }
}

impl KagemushaCanonicalDecodeSchema for offline::KagemushaRecursiveSpendRedeemUnsignedV4 {
    const EXTRA_ENCODED_ALLOCATION_MULTIPLIER: usize =
        offline::KAGEMUSHA_REDEEM_CANONICAL_DECODE_EXTRA_ALLOCATION_MULTIPLIER_V4;
    const FIXED_ALLOCATION_ALLOWANCE: usize =
        offline::KAGEMUSHA_REDEEM_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;

    fn preflight_canonical_archive(bytes: &[u8]) -> Result<(), norito::Error> {
        offline::preflight_kagemusha_redeem_unsigned_archive_v4(bytes)
    }
}

impl KagemushaCanonicalDecodeSchema for KagemushaRecursiveSpendRedeemBuildResultV4 {
    const EXTRA_ENCODED_ALLOCATION_MULTIPLIER: usize =
        offline::KAGEMUSHA_REDEEM_BUILD_RESULT_CANONICAL_DECODE_EXTRA_ALLOCATION_MULTIPLIER_V4;
    const FIXED_ALLOCATION_ALLOWANCE: usize =
        offline::KAGEMUSHA_REDEEM_BUILD_RESULT_CANONICAL_DECODE_FIXED_ALLOCATION_ALLOWANCE_V4;

    fn preflight_canonical_archive(bytes: &[u8]) -> Result<(), norito::Error> {
        offline::preflight_kagemusha_redeem_build_result_archive_v4(bytes)
    }
}

fn decode_canonical_kagemusha_archive_with_cleanup_and_profile<T, F>(
    bytes: &[u8],
    extra_encoded_allocation_multiplier: usize,
    fixed_allocation_allowance: usize,
    mut cleanup: F,
) -> BridgeResult<T>
where
    T: KagemushaCanonicalDecodeSchema + NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
    F: FnMut(&mut T),
{
    if kagemusha_archive_out_of_bounds(bytes.len()) {
        return Err(KagemushaProofError);
    }
    T::preflight_canonical_archive(bytes).map_err(|_| KagemushaProofError)?;
    let header =
        norito::core::Header::read(std::io::Cursor::new(bytes)).map_err(|_| KagemushaProofError)?;
    if header.compression != norito::Compression::None
        || header.flags != norito::core::default_encode_flags()
    {
        return Err(KagemushaProofError);
    }

    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let _payload_context = norito::core::PayloadCtxGuard::enter(bytes);
    let mut value: T = norito::decode_from_bytes_with_limits(
        bytes,
        kagemusha_canonical_decode_limits_with_profile(
            bytes.len(),
            extra_encoded_allocation_multiplier,
            fixed_allocation_allowance,
        ),
    )
    .map_err(|_| KagemushaProofError)?;
    // Local-only archives can contain transient note openings. Always wipe the
    // byte-for-byte comparison copy, and clean a fully decoded sensitive value
    // before returning any post-decode canonicality error.
    let canonical = match norito::encode_canonical(&value) {
        Ok(canonical) => Zeroizing::new(canonical),
        Err(_) => {
            cleanup(&mut value);
            return Err(KagemushaProofError);
        }
    };
    if canonical.as_slice() != bytes {
        cleanup(&mut value);
        return Err(KagemushaProofError);
    }
    Ok(value)
}

fn decode_canonical_kagemusha_archive_with_cleanup<T, F>(
    bytes: &[u8],
    cleanup: F,
) -> BridgeResult<T>
where
    T: KagemushaCanonicalDecodeSchema + NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
    F: FnMut(&mut T),
{
    decode_canonical_kagemusha_archive_with_cleanup_and_profile(
        bytes,
        T::EXTRA_ENCODED_ALLOCATION_MULTIPLIER,
        T::FIXED_ALLOCATION_ALLOWANCE,
        cleanup,
    )
}

fn decode_canonical_kagemusha_archive<T>(bytes: &[u8]) -> BridgeResult<T>
where
    T: KagemushaCanonicalDecodeSchema + NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    decode_canonical_kagemusha_archive_with_cleanup(bytes, |_| {})
}

fn decode_canonical_kagemusha_sensitive_archive<T>(bytes: &[u8]) -> BridgeResult<T>
where
    T: KagemushaCanonicalDecodeSchema + KagemushaSensitiveArchive + NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    decode_canonical_kagemusha_archive_with_cleanup(bytes, |value: &mut T| {
        value.zeroize_sensitive();
    })
}

unsafe fn write_kagemusha_archive_bridge(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    bytes: &[u8],
) -> BridgeResult<()> {
    clear_bridge_output(out_ptr, out_len);
    if out_ptr.is_null() || out_len.is_null() {
        return Err(NullPointerError);
    }
    if kagemusha_archive_out_of_bounds(bytes.len()) {
        return Err(KagemushaProofError);
    }
    unsafe { write_bytes_bridge(out_ptr, out_len, bytes) }
}

unsafe fn write_kagemusha_archive_pair(
    first_ptr: *mut *mut c_uchar,
    first_len: *mut c_ulong,
    first: &[u8],
    second_ptr: *mut *mut c_uchar,
    second_len: *mut c_ulong,
    second: &[u8],
) -> BridgeResult<()> {
    clear_required_output(first_ptr, first_len)?;
    clear_required_output(second_ptr, second_len)?;
    if first_ptr == second_ptr
        || first_len == second_len
        || kagemusha_archive_out_of_bounds(first.len())
        || kagemusha_archive_out_of_bounds(second.len())
    {
        return Err(KagemushaProofError);
    }
    unsafe { write_bytes_bridge(first_ptr, first_len, first) }?;
    if let Err(error) = unsafe { write_bytes_bridge(second_ptr, second_len, second) } {
        let allocated = unsafe { *first_ptr };
        connect_norito_free(allocated);
        clear_bridge_output(first_ptr, first_len);
        return Err(error);
    }
    Ok(())
}

struct KagemushaArchiveOutput<'a> {
    ptr: *mut *mut c_uchar,
    len: *mut c_ulong,
    bytes: &'a [u8],
}

unsafe fn write_kagemusha_archive_outputs(
    outputs: &[KagemushaArchiveOutput<'_>],
) -> BridgeResult<()> {
    for (index, output) in outputs.iter().enumerate() {
        if let Err(error) = unsafe { write_bytes_bridge(output.ptr, output.len, output.bytes) } {
            for published in &outputs[..index] {
                connect_norito_free(unsafe { *published.ptr });
                clear_bridge_output(published.ptr, published.len);
            }
            return Err(error);
        }
    }
    Ok(())
}

unsafe fn write_kagemusha_archive_triple(
    first: KagemushaArchiveOutput<'_>,
    second: KagemushaArchiveOutput<'_>,
    third: KagemushaArchiveOutput<'_>,
) -> BridgeResult<()> {
    let outputs = [first, second, third];
    for output in &outputs {
        clear_bridge_output(output.ptr, output.len);
    }
    if outputs
        .iter()
        .any(|output| output.ptr.is_null() || output.len.is_null())
    {
        return Err(NullPointerError);
    }
    if outputs[0].ptr == outputs[1].ptr
        || outputs[0].ptr == outputs[2].ptr
        || outputs[1].ptr == outputs[2].ptr
        || outputs[0].len == outputs[1].len
        || outputs[0].len == outputs[2].len
        || outputs[1].len == outputs[2].len
        || outputs
            .iter()
            .any(|output| kagemusha_archive_out_of_bounds(output.bytes.len()))
    {
        return Err(KagemushaProofError);
    }
    unsafe { write_kagemusha_archive_outputs(&outputs) }
}

unsafe fn write_kagemusha_archive_quad(
    first: KagemushaArchiveOutput<'_>,
    second: KagemushaArchiveOutput<'_>,
    third: KagemushaArchiveOutput<'_>,
    fourth: KagemushaArchiveOutput<'_>,
) -> BridgeResult<()> {
    let outputs = [first, second, third, fourth];
    for output in &outputs {
        clear_bridge_output(output.ptr, output.len);
        if output.ptr.is_null()
            || output.len.is_null()
            || kagemusha_archive_out_of_bounds(output.bytes.len())
        {
            return Err(if output.ptr.is_null() || output.len.is_null() {
                NullPointerError
            } else {
                KagemushaProofError
            });
        }
    }
    for left in 0..outputs.len() {
        for right in left + 1..outputs.len() {
            if outputs[left].ptr == outputs[right].ptr || outputs[left].len == outputs[right].len {
                return Err(KagemushaProofError);
            }
        }
    }
    unsafe { write_kagemusha_archive_outputs(&outputs) }
}

unsafe fn write_kagemusha_secret_bytes(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    bytes: &[u8],
) -> BridgeResult<()> {
    clear_bridge_output(out_ptr, out_len);
    if out_ptr.is_null() || out_len.is_null() {
        return Err(NullPointerError);
    }
    require_kagemusha_archive_bound(
        bytes.len(),
        KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_RESULT_MAX_BYTES_V4,
    )?;
    let output_len = c_ulong::try_from(bytes.len()).map_err(|_| KagemushaProofError)?;
    let total = KAGEMUSHA_SECRET_BUFFER_HEADER_BYTES
        .checked_add(bytes.len())
        .ok_or(BridgeError::Alloc)?;
    let allocation = unsafe { malloc(total) };
    if allocation.is_null() {
        return Err(BridgeError::Alloc);
    }
    unsafe {
        let header = allocation.cast::<KagemushaSecretBufferHeader>();
        ptr::write(
            header,
            KagemushaSecretBufferHeader {
                magic: KAGEMUSHA_SECRET_BUFFER_HEADER_MAGIC,
                len: bytes.len(),
                len_complement: !bytes.len(),
            },
        );
        let payload = allocation
            .cast::<u8>()
            .add(KAGEMUSHA_SECRET_BUFFER_HEADER_BYTES);
        ptr::copy_nonoverlapping(bytes.as_ptr(), payload, bytes.len());
        *out_ptr = payload;
        *out_len = output_len;
    }
    Ok(())
}

unsafe fn kagemusha_secret_buffer_header_from_payload(
    ptr_: *mut c_uchar,
) -> *mut KagemushaSecretBufferHeader {
    unsafe {
        ptr_.sub(KAGEMUSHA_SECRET_BUFFER_HEADER_BYTES)
            .cast::<KagemushaSecretBufferHeader>()
    }
}

unsafe fn clear_kagemusha_secret_allocated_buffer(ptr_: *mut c_uchar) -> Option<*mut c_uchar> {
    if ptr_.is_null() {
        return None;
    }
    let header = unsafe { kagemusha_secret_buffer_header_from_payload(ptr_) };
    let valid = unsafe {
        (*header).magic == KAGEMUSHA_SECRET_BUFFER_HEADER_MAGIC
            && (*header).len > 0
            && (*header).len
                <= KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_RESULT_MAX_BYTES_V4
            && (*header).len_complement == !(*header).len
    };
    if !valid {
        return None;
    }
    let len = unsafe { (*header).len };
    unsafe {
        ptr::write_bytes(ptr_, 0, len);
        ptr::write_bytes(header.cast::<u8>(), 0, KAGEMUSHA_SECRET_BUFFER_HEADER_BYTES);
    }
    Some(header.cast::<c_uchar>())
}

fn parse_account_id(value: String) -> BridgeResult<AccountId> {
    AccountId::parse_encoded(&value)
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .map_err(|_| BridgeError::Authority)
}

fn parse_account_id_for_chain(value: String, chain_discriminant: u16) -> BridgeResult<AccountId> {
    let _chain_discriminant = ChainDiscriminantGuard::enter(chain_discriminant);
    parse_account_id(value)
}

fn parse_destination(value: String) -> BridgeResult<AccountId> {
    AccountId::parse_encoded(&value)
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .map_err(|_| BridgeError::Destination)
}

fn parse_asset_definition(value: String) -> BridgeResult<AssetDefinitionId> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(BridgeError::AssetDefinition);
    }

    AssetDefinitionId::parse_address_literal(trimmed).map_err(|_| BridgeError::AssetDefinition)
}

fn parse_asset_definition_with_balance_scope(
    value: String,
) -> BridgeResult<(AssetDefinitionId, AssetBalanceScope)> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(BridgeError::AssetDefinition);
    }
    let Some((definition_literal, scope_literal)) = trimmed.split_once("#dataspace:") else {
        return parse_asset_definition(trimmed.to_owned())
            .map(|definition| (definition, AssetBalanceScope::Global));
    };
    if definition_literal.is_empty() || scope_literal.is_empty() || scope_literal.contains('#') {
        return Err(BridgeError::AssetDefinition);
    }
    let definition = parse_asset_definition(definition_literal.to_owned())?;
    let dataspace_id = scope_literal
        .parse::<u64>()
        .map(DataSpaceId::new)
        .map_err(|_| BridgeError::AssetDefinition)?;
    Ok((definition, AssetBalanceScope::Dataspace(dataspace_id)))
}

fn parse_quantity(value: String) -> BridgeResult<Quantity> {
    Quantity::from_str(&value).map_err(|_| BridgeError::Quantity)
}

fn parse_public_quantity(value: String) -> BridgeResult<Quantity> {
    let quantity = parse_quantity(value.clone())?;
    if quantity.to_string() != value {
        return Err(BridgeError::Quantity);
    }
    Ok(quantity)
}

fn parse_private_key_with_algorithm(
    bytes: &[u8],
    algorithm: Algorithm,
) -> BridgeResult<PrivateKey> {
    PrivateKey::from_bytes(algorithm, bytes).map_err(|_| BridgeError::PrivateKey)
}

fn parse_algorithm_code(code: u8) -> BridgeResult<Algorithm> {
    Algorithm::try_from(code).map_err(|_| BridgeError::UnsupportedAlgorithm)
}

fn checked_public_key_payload(public_key: &PublicKey) -> BridgeResult<&[u8]> {
    public_key
        .try_to_bytes()
        .map(|(_algorithm, payload)| payload)
        .map_err(|_| BridgeError::PrivateKey)
}

fn parse_ttl(ttl_ms: u64, present: bool) -> BridgeResult<Option<NonZeroU64>> {
    if !present {
        return Ok(None);
    }
    NonZeroU64::new(ttl_ms)
        .map(Some)
        .ok_or(BridgeError::InvalidTtl)
}

fn parse_nonce(nonce: u32, present: bool) -> BridgeResult<Option<NonZeroU32>> {
    if !present {
        return Ok(None);
    }
    NonZeroU32::new(nonce)
        .map(Some)
        .ok_or(BridgeError::InvalidNonce)
}

fn parse_zk_asset_mode(code: u8) -> BridgeResult<zk::ZkAssetMode> {
    match code {
        0 => Ok(zk::ZkAssetMode::ZkNative),
        1 => Ok(zk::ZkAssetMode::Hybrid),
        _ => Err(BridgeError::ZkAssetMode),
    }
}

fn parse_voting_mode(code: u8) -> BridgeResult<VotingMode> {
    match code {
        0 => Ok(VotingMode::Zk),
        1 => Ok(VotingMode::Plain),
        _ => Err(GovernanceError),
    }
}

fn parse_name(value: String) -> BridgeResult<Name> {
    Name::from_str(&value).map_err(|_| BridgeError::MetadataKey)
}

unsafe fn parse_fee_payment_intent_bridge(
    ptr: *const c_uchar,
    len: c_ulong,
) -> BridgeResult<FeePaymentIntent> {
    if ptr.is_null() || len == 0 {
        return Err(BridgeError::FeePayment);
    }
    let bytes = unsafe { slice::from_raw_parts(ptr, len as usize) };
    let intent =
        norito::json::from_slice::<FeePaymentIntent>(bytes).map_err(|_| BridgeError::FeePayment)?;
    intent.validate().map_err(|_| BridgeError::FeePayment)?;
    Ok(intent)
}

fn parse_json_value(bytes: &[u8]) -> BridgeResult<Json> {
    let value: norito::json::Value =
        norito::json::from_slice(bytes).map_err(|_| BridgeError::MetadataValue)?;
    Json::from_norito_value_ref(&value).map_err(|_| BridgeError::MetadataValue)
}

fn normalize_zk_ballot_public_inputs(value: &mut JsonValue) -> BridgeResult<()> {
    let map = match value {
        JsonValue::Object(map) => map,
        _ => return Err(GovernanceError),
    };
    reject_zk_public_input_key(map, "durationBlocks", "duration_blocks")?;
    reject_zk_public_input_key(map, "root_hint_hex", "root_hint")?;
    reject_zk_public_input_key(map, "rootHintHex", "root_hint")?;
    reject_zk_public_input_key(map, "rootHint", "root_hint")?;
    reject_zk_public_input_key(map, "nullifier_hex", "nullifier")?;
    reject_zk_public_input_key(map, "nullifierHex", "nullifier")?;
    canonicalize_hex32_public_input(map, "root_hint")?;
    canonicalize_hex32_public_input(map, "nullifier")?;
    let has_owner = zk_hint_present(map, "owner");
    let has_amount = zk_hint_present(map, "amount");
    let has_duration = zk_hint_present(map, "duration_blocks");
    let any = has_owner || has_amount || has_duration;
    if any && !(has_owner && has_amount && has_duration) {
        return Err(GovernanceError);
    }
    ensure_zk_public_input_owner_canonical(map)?;
    ensure_zk_public_input_amount_canonical(map)?;
    Ok(())
}

fn reject_zk_public_input_key(map: &JsonMap, key: &str, _canonical: &str) -> BridgeResult<()> {
    if map.contains_key(key) {
        return Err(GovernanceError);
    }
    Ok(())
}

fn ensure_zk_public_input_owner_canonical(map: &JsonMap) -> BridgeResult<()> {
    let Some(value) = map.get("owner") else {
        return Ok(());
    };
    if matches!(value, JsonValue::Null) {
        return Ok(());
    }
    let owner = value.as_str().ok_or(GovernanceError)?;
    let canonical = AccountId::canonicalize(owner).map_err(|_| GovernanceError)?;
    if canonical != owner {
        return Err(GovernanceError);
    }
    Ok(())
}

fn ensure_zk_public_input_amount_canonical(map: &JsonMap) -> BridgeResult<()> {
    let Some(value) = map.get("amount") else {
        return Ok(());
    };
    if matches!(value, JsonValue::Null) {
        return Ok(());
    }
    let amount = value.as_str().ok_or(GovernanceError)?;
    parse_public_quantity(amount.to_owned())
        .map(|_| ())
        .map_err(|_| GovernanceError)
}

fn canonicalize_hex32_public_input(map: &mut JsonMap, key: &str) -> BridgeResult<()> {
    let Some(value) = map.get_mut(key) else {
        return Ok(());
    };
    if matches!(value, JsonValue::Null) {
        return Ok(());
    }
    let raw = value.as_str().ok_or(GovernanceError)?;
    let canonical = canonicalize_hex32_value(raw).ok_or(GovernanceError)?;
    *value = JsonValue::String(canonical);
    Ok(())
}

fn canonicalize_hex32_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let without_scheme = if let Some((scheme, rest)) = trimmed.split_once(':') {
        if scheme.is_empty() || scheme.eq_ignore_ascii_case("blake2b32") {
            rest
        } else {
            return None;
        }
    } else {
        trimmed
    };
    let body = without_scheme.trim();
    let body = body
        .strip_prefix("0x")
        .or_else(|| body.strip_prefix("0X"))
        .unwrap_or(body)
        .trim();
    if body.len() != 64 || !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(body.to_ascii_lowercase())
}

fn zk_hint_present(map: &JsonMap, key: &str) -> bool {
    map.get(key)
        .map(|value| !matches!(value, JsonValue::Null))
        .unwrap_or(false)
}

fn parse_hex_32(hex_str: &str) -> BridgeResult<[u8; 32]> {
    let bytes = hex::decode(hex_str).map_err(|_| BridgeError::Hex)?;
    bytes.try_into().map_err(|_| BridgeError::Hex)
}

fn parse_account_list(bytes: &[u8]) -> BridgeResult<Vec<AccountId>> {
    let raw: Vec<String> = norito::json::from_slice(bytes).map_err(|_| BridgeError::AccountList)?;
    raw.into_iter().map(parse_account_id).collect()
}

enum MetadataTarget {
    Domain(DomainId),
    Account(AccountId),
    Rwa(RwaId),
    AssetDefinition(AssetDefinitionId),
    Asset(AssetId),
}

fn parse_metadata_target(kind: u8, object: String) -> BridgeResult<MetadataTarget> {
    match kind {
        0 => DomainId::parse_fully_qualified(&object)
            .map(MetadataTarget::Domain)
            .map_err(|_| BridgeError::MetadataTarget),
        1 => parse_account_id(object).map(MetadataTarget::Account),
        4 => object
            .parse::<RwaId>()
            .map(MetadataTarget::Rwa)
            .map_err(|_| BridgeError::MetadataTarget),
        2 => parse_asset_definition(object).map(MetadataTarget::AssetDefinition),
        3 => AssetId::parse_literal(&object)
            .map(MetadataTarget::Asset)
            .map_err(|_| BridgeError::MetadataTarget),
        _ => Err(BridgeError::MetadataTarget),
    }
}

fn build_set_metadata_instruction(
    target: MetadataTarget,
    key: Name,
    value: Json,
) -> InstructionBox {
    match target {
        MetadataTarget::Domain(id) => InstructionBox::from(SetKeyValue::domain(id, key, value)),
        MetadataTarget::Account(id) => InstructionBox::from(SetKeyValue::account(id, key, value)),
        MetadataTarget::Rwa(id) => InstructionBox::from(SetKeyValue::rwa(id, key, value)),
        MetadataTarget::AssetDefinition(id) => {
            InstructionBox::from(SetKeyValue::asset_definition(id, key, value))
        }
        MetadataTarget::Asset(id) => InstructionBox::from(SetAssetKeyValue::new(id, key, value)),
    }
}

fn build_remove_metadata_instruction(target: MetadataTarget, key: Name) -> InstructionBox {
    match target {
        MetadataTarget::Domain(id) => InstructionBox::from(RemoveKeyValue::domain(id, key)),
        MetadataTarget::Account(id) => InstructionBox::from(RemoveKeyValue::account(id, key)),
        MetadataTarget::Rwa(id) => InstructionBox::from(RemoveKeyValue::rwa(id, key)),
        MetadataTarget::AssetDefinition(id) => {
            InstructionBox::from(RemoveKeyValue::asset_definition(id, key))
        }
        MetadataTarget::Asset(id) => InstructionBox::from(RemoveAssetKeyValue::new(id, key)),
    }
}

fn parse_verifying_key_id_value(value: &str) -> BridgeResult<VerifyingKeyId> {
    let trimmed = value.trim();
    let (backend, name) = trimmed.split_once(':').ok_or(BridgeError::VerifyingKeyId)?;
    if backend.is_empty() || name.is_empty() {
        return Err(BridgeError::VerifyingKeyId);
    }
    Ok(VerifyingKeyId::new(backend, name))
}

unsafe fn parse_optional_verifying_key_id(
    ptr: *const c_char,
    len: c_ulong,
    present: c_uchar,
) -> BridgeResult<Option<VerifyingKeyId>> {
    if present == 0 {
        return Ok(None);
    }
    let raw = unsafe { read_string_bridge(ptr, len) }?;
    if raw.trim().is_empty() {
        return Err(BridgeError::VerifyingKeyId);
    }
    parse_verifying_key_id_value(&raw).map(Some)
}

fn write_hash(
    out_hash_ptr: *mut c_uchar,
    out_hash_len: c_ulong,
    hash: &[u8; 32],
) -> BridgeResult<()> {
    if out_hash_ptr.is_null() {
        return Err(NullPointerError);
    }
    if out_hash_len < hash.len() as c_ulong {
        return Err(BridgeError::HashOutBuffer);
    }
    unsafe {
        ptr::copy_nonoverlapping(hash.as_ptr(), out_hash_ptr, hash.len());
    }
    Ok(())
}

fn clear_bridge_output(out_ptr: *mut *mut c_uchar, out_len: *mut c_ulong) {
    if !out_ptr.is_null() {
        unsafe {
            *out_ptr = ptr::null_mut();
        }
    }
    if !out_len.is_null() {
        unsafe {
            *out_len = 0;
        }
    }
}

fn clear_required_output(out_ptr: *mut *mut c_uchar, out_len: *mut c_ulong) -> BridgeResult<()> {
    clear_bridge_output(out_ptr, out_len);
    if out_ptr.is_null() || out_len.is_null() {
        return Err(NullPointerError);
    }
    Ok(())
}

fn bridge_result_to_code(result: BridgeResult<()>) -> c_int {
    match result {
        Ok(()) => 0,
        Err(err) => err.code(),
    }
}

const PRIVACY_BUFFER_HEADER_MAGIC: u64 = 0x4952_5041_484f_5249;
const PRIVACY_BUFFER_HEADER_BYTES: usize = std::mem::size_of::<PrivacyBufferHeader>();
const PRIVACY_NATIVE_OUTPUT_MAX_BYTES_V1: usize =
    if PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES_V1
        > PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1
    {
        PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES_V1
    } else {
        PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1
    };
#[repr(C)]
#[derive(Clone, Copy)]
struct PrivacyBufferHeader {
    magic: u64,
    len: usize,
}

fn privacy_compiled_profile_catalog() -> Result<PrivacyCompiledProfileCatalogV1, c_int> {
    let catalog = compiled_privacy_profile_catalog_v1().map_err(|_| ERR_CONNECT_ENCODE)?;
    debug_assert_eq!(catalog.protocols.len(), PrivacyProtocolIdV1::ALL.len());
    debug_assert!(
        catalog
            .protocols
            .iter()
            .map(|row| row.protocol_id)
            .eq(PrivacyProtocolIdV1::ALL)
    );
    Ok(catalog)
}

unsafe fn write_privacy_bytes(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    bytes: &[u8],
) -> Result<(), c_int> {
    if out_ptr.is_null() || out_len.is_null() {
        return Err(ERR_NULL_PTR);
    }
    let len = bytes.len();
    if len == 0 {
        unsafe {
            *out_ptr = ptr::null_mut();
            *out_len = 0;
        }
        return Ok(());
    }
    if len > PRIVACY_NATIVE_OUTPUT_MAX_BYTES_V1 {
        return Err(ERR_CONNECT_ENCODE);
    }
    let total = PRIVACY_BUFFER_HEADER_BYTES
        .checked_add(len)
        .ok_or(ERR_ALLOC)?;
    let mem = unsafe { malloc(total) };
    if mem.is_null() {
        return Err(ERR_ALLOC);
    }
    unsafe {
        let header = mem.cast::<PrivacyBufferHeader>();
        ptr::write(
            header,
            PrivacyBufferHeader {
                magic: PRIVACY_BUFFER_HEADER_MAGIC,
                len,
            },
        );
        let payload = (mem.cast::<u8>()).add(PRIVACY_BUFFER_HEADER_BYTES);
        ptr::copy_nonoverlapping(bytes.as_ptr(), payload, len);
        *out_ptr = payload;
        *out_len = len as c_ulong;
    }
    Ok(())
}

unsafe fn privacy_buffer_header_from_payload(ptr_: *mut c_uchar) -> *mut PrivacyBufferHeader {
    unsafe {
        ptr_.sub(PRIVACY_BUFFER_HEADER_BYTES)
            .cast::<PrivacyBufferHeader>()
    }
}

unsafe fn clear_privacy_allocated_buffer(ptr_: *mut c_uchar) -> *mut c_uchar {
    if ptr_.is_null() {
        return ptr_;
    }
    let header = unsafe { privacy_buffer_header_from_payload(ptr_) };
    let valid = unsafe {
        (*header).magic == PRIVACY_BUFFER_HEADER_MAGIC
            && (*header).len > 0
            && (*header).len <= PRIVACY_NATIVE_OUTPUT_MAX_BYTES_V1
    };
    if !valid {
        return ptr_;
    }
    let len = unsafe { (*header).len };
    unsafe {
        ptr::write_bytes(ptr_, 0, len);
        ptr::write_bytes(header.cast::<u8>(), 0, PRIVACY_BUFFER_HEADER_BYTES);
    }
    header.cast::<c_uchar>()
}

fn write_privacy_compiled_profile_catalog(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_ptr, out_len);
    if out_ptr.is_null() || out_len.is_null() {
        return ERR_NULL_PTR;
    }
    let Ok(catalog) = privacy_compiled_profile_catalog() else {
        return ERR_CONNECT_ENCODE;
    };
    let bytes = match norito::encode_canonical(&catalog) {
        Ok(bytes) => bytes,
        Err(_) => return ERR_CONNECT_ENCODE,
    };
    let mut bytes = bytes;
    let result = if bytes.len() > PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES_V1
        || !validate_local_privacy_compiled_profile_catalog_archive_v1(&bytes).is_valid()
    {
        ERR_CONNECT_ENCODE
    } else {
        match unsafe { write_privacy_bytes(out_ptr, out_len, &bytes) } {
            Ok(()) => 0,
            Err(code) => code,
        }
    };
    bytes.fill(0);
    result
}

#[doc = "Return this binary's canonical local compiled-profile catalog.\n\nThe catalog contains no committed height, consensus policy, activation, or\nreadiness state. A client must fetch an authoritative capability snapshot\nfrom live Torii before treating any protocol as ready for proof submission.\nThe output must be released with [`iroha_privacy_free_buffer`].\n\n# Safety\n\n`out_ptr` and `out_len` must be valid writable pointers for this call."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn iroha_privacy_compiled_profile_catalog_v1(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    write_privacy_compiled_profile_catalog(out_ptr, out_len)
}

#[doc = "Validate one archive as this binary's exact local compiled-profile catalog.\n\nThe return value is a stable\n[`PrivacyCompiledProfileCatalogArchiveValidationStatusV1`] discriminant.\nOnly zero means the archive matches this binary. Success says nothing about\ncommitted governance state or network readiness.\n\n# Safety\n\nFor a non-zero `archive_len`, `archive_ptr` must reference at least that\nmany readable bytes for the duration of this call."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn iroha_privacy_validate_compiled_profile_catalog_v1(
    archive_ptr: *const c_uchar,
    archive_len: c_ulong,
) -> c_int {
    if archive_ptr.is_null() {
        return PrivacyCompiledProfileCatalogArchiveValidationStatusV1::NullPointer.code();
    }
    let Ok(archive_len) = usize::try_from(archive_len) else {
        return PrivacyCompiledProfileCatalogArchiveValidationStatusV1::ArchiveTooLarge.code();
    };
    if archive_len > PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES_V1 {
        return PrivacyCompiledProfileCatalogArchiveValidationStatusV1::ArchiveTooLarge.code();
    }
    let archive = unsafe { slice::from_raw_parts(archive_ptr, archive_len) };
    validate_local_privacy_compiled_profile_catalog_archive_v1(archive).code()
}

#[doc = "Return the complete Rust-derived exact-12 transaction-layer KAT bundle.\n\nThe output is canonical Norito and must be released with\n[`iroha_privacy_free_buffer`].\n\n# Safety\n\n`out_ptr` and `out_len` must be valid writable pointers for this call."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn iroha_privacy_exact12_fixture_bundle_v1(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_ptr, out_len);
    if out_ptr.is_null() || out_len.is_null() {
        return ERR_NULL_PTR;
    }
    let Ok(mut bytes) = privacy_exact12_fixture_bundle_bytes_v1() else {
        return ERR_CONNECT_ENCODE;
    };
    let result = if bytes.len() > PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1
        || !validate_privacy_exact12_fixture_bundle_v1(&bytes).is_valid()
    {
        ERR_CONNECT_ENCODE
    } else {
        match unsafe { write_privacy_bytes(out_ptr, out_len, &bytes) } {
            Ok(()) => 0,
            Err(code) => code,
        }
    };
    bytes.fill(0);
    result
}

#[doc = "Validate one untrusted canonical exact-12 transaction-layer KAT bundle.\n\n# Safety\n\nFor a non-zero `archive_len`, `archive_ptr` must reference at least that\nmany readable bytes for the duration of this call."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn iroha_privacy_validate_exact12_fixture_bundle_v1(
    archive_ptr: *const c_uchar,
    archive_len: c_ulong,
) -> c_int {
    if archive_ptr.is_null() {
        return PrivacyExact12FixtureBundleValidationStatusV1::NullPointer.code();
    }
    let Ok(archive_len) = usize::try_from(archive_len) else {
        return PrivacyExact12FixtureBundleValidationStatusV1::ArchiveTooLarge.code();
    };
    if archive_len > PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1 {
        return PrivacyExact12FixtureBundleValidationStatusV1::ArchiveTooLarge.code();
    }
    let archive = unsafe { slice::from_raw_parts(archive_ptr, archive_len) };
    validate_privacy_exact12_fixture_bundle_v1(archive).code()
}

fn parse_multisig_spec_bytes(ptr: *const c_char, len: c_ulong) -> BridgeResult<MultisigSpec> {
    if ptr.is_null() || len == 0 {
        return Err(BridgeError::MultisigSpec);
    }
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len as usize) };
    norito::json::from_slice::<MultisigSpec>(bytes).map_err(|_| BridgeError::MultisigSpec)
}

fn parse_identifier_receipt_bytes(
    ptr: *const c_char,
    len: c_ulong,
) -> BridgeResult<IdentifierResolutionReceipt> {
    if ptr.is_null() || len == 0 {
        return Err(IdentifierReceiptError);
    }
    let bytes = unsafe { slice::from_raw_parts(ptr as *const u8, len as usize) };
    let value = norito::json::from_slice::<JsonValue>(bytes).map_err(|_| IdentifierReceiptError)?;
    parse_identifier_receipt_value(value)
}

fn parse_identifier_receipt_value(value: JsonValue) -> BridgeResult<IdentifierResolutionReceipt> {
    let JsonValue::Object(object) = value else {
        return Err(IdentifierReceiptError);
    };

    let payload = parse_identifier_receipt_payload_value(
        object.get("payload").ok_or(IdentifierReceiptError)?,
    )?;
    let attestation = parse_identifier_receipt_attestation(
        object.get("attestation").ok_or(IdentifierReceiptError)?,
    )?;
    Ok(IdentifierResolutionReceipt {
        payload,
        attestation,
    })
}

fn validate_identifier_claim_account(
    account: &AccountId,
    receipt: &IdentifierResolutionReceipt,
) -> BridgeResult<()> {
    if &receipt.payload.account_id != account {
        return Err(IdentifierReceiptError);
    }
    Ok(())
}

fn parse_identifier_receipt_attestation(
    value: &JsonValue,
) -> BridgeResult<RamLfeReceiptAttestation> {
    let object = value.as_object().ok_or(IdentifierReceiptError)?;
    let kind = parse_identifier_exact_str(object.get("kind").ok_or(IdentifierReceiptError)?)?;
    match kind.as_str() {
        "signed" => {
            let algorithm = parse_identifier_receipt_signature_algorithm(object.get("algorithm"))?;
            parse_identifier_receipt_signature_for_algorithm(object.get("signature"), algorithm)
                .map(RamLfeReceiptAttestation::Signed)
        }
        "proof" => {
            let proof_backend = parse_identifier_exact_str(
                object.get("proof_backend").ok_or(IdentifierReceiptError)?,
            )?;
            let proof_b64 =
                parse_identifier_exact_str(object.get("proof_b64").ok_or(IdentifierReceiptError)?)?;
            let bytes = b64gp::STANDARD
                .decode(proof_b64)
                .map_err(|_| IdentifierReceiptError)?;
            Ok(RamLfeReceiptAttestation::Proof(ProofBox::new(
                proof_backend,
                bytes,
            )))
        }
        _ => Err(IdentifierReceiptError),
    }
}

fn parse_identifier_receipt_signature_algorithm(
    value: Option<&JsonValue>,
) -> BridgeResult<Algorithm> {
    let algorithm = value
        .and_then(JsonValue::as_str)
        .ok_or(IdentifierReceiptError)?;
    if algorithm.is_empty() || algorithm.trim() != algorithm {
        return Err(IdentifierReceiptError);
    }
    algorithm
        .parse::<Algorithm>()
        .map_err(|_| IdentifierReceiptError)
}

fn parse_identifier_receipt_signature(value: Option<&JsonValue>) -> BridgeResult<Signature> {
    let signature_hex = value
        .and_then(JsonValue::as_str)
        .ok_or(IdentifierReceiptError)?;
    let signature_bytes = decode_identifier_receipt_hex(signature_hex)?;
    iroha_crypto::ed25519_parse_signature(&signature_bytes).map_err(|_| IdentifierReceiptError)
}

fn parse_identifier_receipt_signature_for_algorithm(
    value: Option<&JsonValue>,
    algorithm: Algorithm,
) -> BridgeResult<Signature> {
    let signature_hex = value
        .and_then(JsonValue::as_str)
        .ok_or(IdentifierReceiptError)?;
    let signature_bytes = decode_identifier_receipt_hex(signature_hex)?;
    match algorithm {
        Algorithm::Ed25519 => iroha_crypto::ed25519_parse_signature(&signature_bytes)
            .map_err(|_| IdentifierReceiptError),
        Algorithm::MlDsa => iroha_crypto::mldsa65_parse_signature(&signature_bytes)
            .map_err(|_| IdentifierReceiptError),
        _ => Signature::try_from_bytes(&signature_bytes).map_err(|_| IdentifierReceiptError),
    }
}

fn parse_identifier_receipt_payload_value(
    value: &JsonValue,
) -> BridgeResult<IdentifierResolutionReceiptPayload> {
    let object = value.as_object().ok_or(IdentifierReceiptError)?;
    let policy_id =
        parse_identifier_policy_id_value(object.get("policy_id").ok_or(IdentifierReceiptError)?)?;
    let execution = parse_identifier_execution_payload_value(
        object.get("execution").ok_or(IdentifierReceiptError)?,
    )?;
    let opening = parse_identifier_output_opening_value(
        object.get("opening").ok_or(IdentifierReceiptError)?,
    )?;
    let opaque_id =
        parse_identifier_opaque_id_value(object.get("opaque_id").ok_or(IdentifierReceiptError)?)?;
    let receipt_hash =
        parse_identifier_hash_value(object.get("receipt_hash").ok_or(IdentifierReceiptError)?)?;
    let uaid = parse_identifier_uaid_value(object.get("uaid").ok_or(IdentifierReceiptError)?)?;
    let account_id =
        parse_identifier_exact_str(object.get("account_id").ok_or(IdentifierReceiptError)?)
            .and_then(|value| parse_account_id(value).map_err(|_| IdentifierReceiptError))?;

    Ok(IdentifierResolutionReceiptPayload {
        policy_id,
        execution,
        opening,
        opaque_id,
        receipt_hash,
        uaid,
        account_id,
    })
}

fn parse_identifier_output_opening_value(
    value: &JsonValue,
) -> BridgeResult<iroha_data_model::ram_lfe::RamLfeOutputOpening> {
    let object = value.as_object().ok_or(IdentifierReceiptError)?;
    let payload_value = object.get("payload").ok_or(IdentifierReceiptError)?;
    let payload_object = payload_value.as_object().ok_or(IdentifierReceiptError)?;
    let program_id = parse_identifier_program_id_value(
        payload_object
            .get("program_id")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let input_ciphertext_hash = parse_identifier_hash_value(
        payload_object
            .get("input_ciphertext_hash")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let output_ciphertext_hash = parse_identifier_hash_value(
        payload_object
            .get("output_ciphertext_hash")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let parameter_digest = parse_identifier_hash_value(
        payload_object
            .get("parameter_digest")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let evaluation_key_digest = parse_identifier_hash_value(
        payload_object
            .get("evaluation_key_digest")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let opened_output_hash = parse_identifier_hash_value(
        payload_object
            .get("opened_output_hash")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let opened_at_ms = payload_object
        .get("opened_at_ms")
        .and_then(JsonValue::as_u64)
        .ok_or(IdentifierReceiptError)?;
    let expires_at_ms = payload_object
        .get("expires_at_ms")
        .and_then(JsonValue::as_u64);
    let signature = parse_identifier_receipt_signature(object.get("signature"))?;
    Ok(iroha_data_model::ram_lfe::RamLfeOutputOpening {
        payload: iroha_data_model::ram_lfe::RamLfeOutputOpeningPayload {
            program_id,
            input_ciphertext_hash,
            output_ciphertext_hash,
            parameter_digest,
            evaluation_key_digest,
            opened_output_hash,
            opened_at_ms,
            expires_at_ms,
        },
        signature,
    })
}

fn parse_identifier_policy_id_value(
    value: &JsonValue,
) -> BridgeResult<iroha_data_model::identifier::IdentifierPolicyId> {
    if value.as_str().is_some() {
        return parse_identifier_exact_str(value)?
            .parse()
            .map_err(|_| IdentifierReceiptError);
    }
    let object = value.as_object().ok_or(IdentifierReceiptError)?;
    let kind = parse_identifier_exact_str(object.get("kind").ok_or(IdentifierReceiptError)?)?;
    let business_rule =
        parse_identifier_exact_str(object.get("business_rule").ok_or(IdentifierReceiptError)?)?;
    format!("{}#{}", kind, business_rule)
        .parse()
        .map_err(|_| IdentifierReceiptError)
}

fn parse_identifier_program_id_value(value: &JsonValue) -> BridgeResult<RamLfeProgramId> {
    if value.as_str().is_some() {
        return parse_identifier_exact_str(value)?
            .parse()
            .map_err(|_| IdentifierReceiptError);
    }
    let object = value.as_object().ok_or(IdentifierReceiptError)?;
    parse_identifier_exact_str(object.get("name").ok_or(IdentifierReceiptError)?)?
        .parse()
        .map_err(|_| IdentifierReceiptError)
}

fn parse_identifier_receipt_backend(value: &JsonValue) -> BridgeResult<RamLfeBackend> {
    let backend = parse_identifier_exact_str(value)?;
    match backend.as_str() {
        "hkdf-sha3-512-prf-v1" => Ok(RamLfeBackend::HkdfSha3_512PrfV1),
        "bfv-affine-sha3-256-v1" => Ok(RamLfeBackend::BfvAffineSha3_256V1),
        "bfv-programmed-sha3-256-v1" => Ok(RamLfeBackend::BfvProgrammedSha3_256V1),
        _ => Err(IdentifierReceiptError),
    }
}

fn parse_identifier_receipt_verification_mode(
    value: &JsonValue,
) -> BridgeResult<RamLfeVerificationMode> {
    let mode = if value.as_str().is_some() {
        parse_identifier_exact_str(value)?
    } else {
        parse_identifier_exact_str(
            value
                .as_object()
                .and_then(|object| object.get("mode"))
                .ok_or(IdentifierReceiptError)?,
        )?
    };
    match mode.as_str() {
        "signed" => Ok(RamLfeVerificationMode::Signed),
        "proof" => Ok(RamLfeVerificationMode::Proof),
        _ => Err(IdentifierReceiptError),
    }
}

fn parse_identifier_exact_str(value: &JsonValue) -> BridgeResult<String> {
    let raw = value.as_str().ok_or(IdentifierReceiptError)?;
    if raw.is_empty() || raw.trim() != raw {
        return Err(IdentifierReceiptError);
    }
    Ok(raw.to_owned())
}

fn parse_identifier_hash_str(value: &str) -> BridgeResult<Hash> {
    if value.is_empty() || value.trim() != value {
        return Err(IdentifierReceiptError);
    }
    let body = if value
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("hash:"))
    {
        norito::literal::parse("hash", value).map_err(|_| IdentifierReceiptError)?
    } else {
        value
    };
    Hash::from_str(body).map_err(|_| IdentifierReceiptError)
}

fn parse_identifier_hash_value(value: &JsonValue) -> BridgeResult<Hash> {
    value
        .as_str()
        .ok_or(IdentifierReceiptError)
        .and_then(parse_identifier_hash_str)
}

fn parse_identifier_opaque_id_value(
    value: &JsonValue,
) -> BridgeResult<iroha_data_model::account::OpaqueAccountId> {
    parse_identifier_exact_str(value)?
        .parse()
        .map_err(|_| IdentifierReceiptError)
}

fn parse_identifier_uaid_value(
    value: &JsonValue,
) -> BridgeResult<iroha_data_model::nexus::UniversalAccountId> {
    parse_identifier_exact_str(value)?
        .parse()
        .map_err(|_| IdentifierReceiptError)
}

fn parse_identifier_execution_payload_value(
    value: &JsonValue,
) -> BridgeResult<RamLfeExecutionReceiptPayload> {
    let object = value.as_object().ok_or(IdentifierReceiptError)?;
    let program_id =
        parse_identifier_program_id_value(object.get("program_id").ok_or(IdentifierReceiptError)?)?;
    let program_digest =
        parse_identifier_hash_value(object.get("program_digest").ok_or(IdentifierReceiptError)?)?;
    let backend =
        parse_identifier_receipt_backend(object.get("backend").ok_or(IdentifierReceiptError)?)?;
    let verification_mode = parse_identifier_receipt_verification_mode(
        object
            .get("verification_mode")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let output_hash =
        parse_identifier_hash_value(object.get("output_hash").ok_or(IdentifierReceiptError)?)?;
    let input_ciphertext_hash = parse_identifier_hash_value(
        object
            .get("input_ciphertext_hash")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let output_ciphertext_hash = parse_identifier_hash_value(
        object
            .get("output_ciphertext_hash")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let parameter_digest = parse_identifier_hash_value(
        object
            .get("parameter_digest")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let evaluation_key_digest = parse_identifier_hash_value(
        object
            .get("evaluation_key_digest")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let associated_data_hash = parse_identifier_hash_value(
        object
            .get("associated_data_hash")
            .ok_or(IdentifierReceiptError)?,
    )?;
    let executed_at_ms = object
        .get("executed_at_ms")
        .and_then(JsonValue::as_u64)
        .ok_or(IdentifierReceiptError)?;
    let expires_at_ms = object.get("expires_at_ms").and_then(JsonValue::as_u64);

    Ok(RamLfeExecutionReceiptPayload {
        program_id,
        program_digest,
        backend,
        verification_mode,
        input_ciphertext_hash,
        output_ciphertext_hash,
        parameter_digest,
        evaluation_key_digest,
        output_hash,
        associated_data_hash,
        executed_at_ms,
        expires_at_ms,
    })
}

fn decode_identifier_receipt_hex(value: &str) -> BridgeResult<Vec<u8>> {
    if value.is_empty() || value.trim() != value {
        return Err(IdentifierReceiptError);
    }
    if value.starts_with("0x") || value.starts_with("0X") {
        return Err(IdentifierReceiptError);
    }
    hex::decode(value).map_err(|_| IdentifierReceiptError)
}

fn write_optional_error(out_ptr: *mut *mut c_uchar, out_len: *mut c_ulong) {
    if !out_ptr.is_null() {
        unsafe { *out_ptr = ptr::null_mut() };
    }
    if !out_len.is_null() {
        unsafe { *out_len = 0 };
    }
}

// ---------------- Signing helpers ----------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_public_key_from_private(
    algorithm_code: u8,
    private_ptr: *const c_uchar,
    private_len: c_ulong,
    out_public_ptr: *mut *mut c_uchar,
    out_public_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        if private_ptr.is_null() || out_public_ptr.is_null() || out_public_len.is_null() {
            return Err(NullPointerError);
        }
        let algorithm = parse_algorithm_code(algorithm_code)?;
        let private_bytes = unsafe { slice::from_raw_parts(private_ptr, private_len as usize) };
        let private_key = parse_private_key_with_algorithm(private_bytes, algorithm)?;
        let key_pair =
            KeyPair::from_private_key(private_key).map_err(|_| BridgeError::PrivateKey)?;
        let public_bytes = checked_public_key_payload(key_pair.public_key())?;
        unsafe { write_bytes_bridge(out_public_ptr, out_public_len, public_bytes) }
    })())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_keypair_from_seed(
    algorithm_code: u8,
    seed_ptr: *const c_uchar,
    seed_len: c_ulong,
    out_private_ptr: *mut *mut c_uchar,
    out_private_len: *mut c_ulong,
    out_public_ptr: *mut *mut c_uchar,
    out_public_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        if seed_ptr.is_null()
            || out_private_ptr.is_null()
            || out_private_len.is_null()
            || out_public_ptr.is_null()
            || out_public_len.is_null()
        {
            return Err(NullPointerError);
        }
        let algorithm = parse_algorithm_code(algorithm_code)?;
        let seed_bytes = unsafe { slice::from_raw_parts(seed_ptr, seed_len as usize) };
        let key_pair = KeyPair::try_from_seed(seed_bytes.to_vec(), algorithm)
            .map_err(|_| BridgeError::ConnectKeypair)?;
        let (public_key, private_key) = key_pair.into_parts();
        let (_alg, private_bytes) = private_key.to_bytes();
        let private_bytes = Zeroizing::new(private_bytes);
        let public_bytes = checked_public_key_payload(&public_key)?;
        match unsafe { write_bytes(out_private_ptr, out_private_len, private_bytes.as_slice()) } {
            Ok(()) => {}
            Err(code) => {
                return Err(match code {
                    ERR_NULL_PTR => NullPointerError,
                    _ => BridgeError::Alloc,
                });
            }
        }
        match unsafe { write_bytes(out_public_ptr, out_public_len, public_bytes) } {
            Ok(()) => Ok(()),
            Err(code) => {
                unsafe {
                    free(*out_private_ptr as *mut _);
                    *out_private_ptr = ptr::null_mut();
                    *out_private_len = 0;
                }
                Err(match code {
                    ERR_NULL_PTR => NullPointerError,
                    _ => BridgeError::Alloc,
                })
            }
        }?;
        Ok(())
    })())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sign_detached(
    algorithm_code: u8,
    private_ptr: *const c_uchar,
    private_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    out_signature_ptr: *mut *mut c_uchar,
    out_signature_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        if private_ptr.is_null()
            || message_ptr.is_null()
            || out_signature_ptr.is_null()
            || out_signature_len.is_null()
        {
            return Err(NullPointerError);
        }
        let algorithm = parse_algorithm_code(algorithm_code)?;
        let private_bytes = unsafe { slice::from_raw_parts(private_ptr, private_len as usize) };
        let message = unsafe { slice::from_raw_parts(message_ptr, message_len as usize) };
        let private_key = parse_private_key_with_algorithm(private_bytes, algorithm)?;
        let signature =
            Signature::try_new(&private_key, message).map_err(|_| BridgeError::SecpSign)?;
        unsafe { write_bytes_bridge(out_signature_ptr, out_signature_len, signature.payload()) }
    })())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_verify_detached(
    algorithm_code: u8,
    public_ptr: *const c_uchar,
    public_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    signature_ptr: *const c_uchar,
    signature_len: c_ulong,
    out_valid: *mut c_uchar,
) -> c_int {
    bridge_result_to_code((|| {
        if public_ptr.is_null()
            || message_ptr.is_null()
            || signature_ptr.is_null()
            || out_valid.is_null()
        {
            return Err(NullPointerError);
        }
        unsafe { *out_valid = 0 };
        let algorithm = parse_algorithm_code(algorithm_code)?;
        let public_bytes = unsafe { slice::from_raw_parts(public_ptr, public_len as usize) };
        let public_key =
            PublicKey::from_bytes(algorithm, public_bytes).map_err(|_| BridgeError::PrivateKey)?;
        let message = unsafe { slice::from_raw_parts(message_ptr, message_len as usize) };
        let signature_bytes =
            unsafe { slice::from_raw_parts(signature_ptr, signature_len as usize) };
        let signature = match connect_signature_from_algorithm_bytes(algorithm, signature_bytes) {
            Some(signature) => signature,
            None => return Ok(()),
        };
        match signature.verify(&public_key, message) {
            Ok(()) => {
                unsafe { *out_valid = 1 };
                Ok(())
            }
            Err(CryptoError::BadSignature) => Ok(()),
            Err(_) => Err(BridgeError::UnsupportedAlgorithm),
        }
    })())
}

// ---------------- Chain discriminant helpers ----------------

static NEXT_CHAIN_DISCRIMINANT_SCOPE_TOKEN: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static CHAIN_DISCRIMINANT_SCOPES: RefCell<Vec<(u64, ChainDiscriminantGuard)>> =
        const { RefCell::new(Vec::new()) };
}

#[doc = "Enter a chain-discriminant override scoped to the current native thread.\n\nThe returned non-zero token must be exited on the same thread and in LIFO\norder. A zero token means that the scope could not be entered."]
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_chain_discriminant_scope_enter(discriminant: u16) -> u64 {
    let token = NEXT_CHAIN_DISCRIMINANT_SCOPE_TOKEN
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_add(1)
        })
        .unwrap_or(0);
    if token == 0 {
        return 0;
    }
    let guard = ChainDiscriminantGuard::enter(discriminant);
    CHAIN_DISCRIMINANT_SCOPES.with(|scopes| {
        let Ok(mut scopes) = scopes.try_borrow_mut() else {
            return 0;
        };
        scopes.push((token, guard));
        token
    })
}

#[doc = "Exit a current-thread chain-discriminant override.\n\nReturns zero on success and `-1` for a zero, wrong-thread, underflow, or\nnon-LIFO token. On failure the active scope stack is left unchanged."]
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_chain_discriminant_scope_exit(token: u64) -> c_int {
    if token == 0 {
        return -1;
    }
    CHAIN_DISCRIMINANT_SCOPES.with(|scopes| {
        let Ok(mut scopes) = scopes.try_borrow_mut() else {
            return -1;
        };
        if scopes.last().map(|(active, _)| *active) != Some(token) {
            return -1;
        }
        scopes.pop();
        0
    })
}

// ---------------- Account address helpers ----------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_account_address_parse(
    input_ptr: *const c_char,
    input_len: c_ulong,
    expected_prefix: u16,
    expected_prefix_present: c_uchar,
    out_canonical_ptr: *mut *mut c_uchar,
    out_canonical_len: *mut c_ulong,
    out_network_prefix: *mut u16,
    out_error_json_ptr: *mut *mut c_uchar,
    out_error_json_len: *mut c_ulong,
) -> c_int {
    if input_ptr.is_null()
        || out_canonical_ptr.is_null()
        || out_canonical_len.is_null()
        || out_network_prefix.is_null()
    {
        return ERR_NULL_PTR;
    }

    write_optional_error(out_error_json_ptr, out_error_json_len);

    let input = match unsafe { read_string_bridge(input_ptr, input_len) } {
        Ok(value) => value,
        Err(err) => return err.code(),
    };
    let expect_prefix = if expected_prefix_present != 0 {
        Some(expected_prefix)
    } else {
        None
    };
    let address = match AccountAddress::parse_encoded(&input, expect_prefix) {
        Ok(value) => value,
        Err(err) => {
            return write_account_address_error(err, out_error_json_ptr, out_error_json_len);
        }
    };
    let canonical_hex = match address.canonical_hex() {
        Ok(value) => value,
        Err(err) => {
            return write_account_address_error(err, out_error_json_ptr, out_error_json_len);
        }
    };
    let hex_body = canonical_hex
        .strip_prefix("0x")
        .unwrap_or(canonical_hex.as_str());
    let canonical = match hex::decode(hex_body) {
        Ok(bytes) => bytes,
        Err(_) => {
            return write_account_address_error(
                AccountAddressError::InvalidHexAddress,
                out_error_json_ptr,
                out_error_json_len,
            );
        }
    };
    unsafe {
        if let Err(code) = write_bytes(out_canonical_ptr, out_canonical_len, &canonical) {
            return code;
        }
    }
    let prefix =
        expect_prefix.unwrap_or_else(iroha_data_model::account::address::chain_discriminant);
    unsafe {
        *out_network_prefix = prefix;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_account_address_render(
    canonical_ptr: *const c_uchar,
    canonical_len: c_ulong,
    network_prefix: u16,
    out_hex_ptr: *mut *mut c_uchar,
    out_hex_len: *mut c_ulong,
    out_i105_ptr: *mut *mut c_uchar,
    out_i105_len: *mut c_ulong,
    out_error_json_ptr: *mut *mut c_uchar,
    out_error_json_len: *mut c_ulong,
) -> c_int {
    if canonical_ptr.is_null()
        || out_hex_ptr.is_null()
        || out_hex_len.is_null()
        || out_i105_ptr.is_null()
        || out_i105_len.is_null()
    {
        return ERR_NULL_PTR;
    }

    write_optional_error(out_error_json_ptr, out_error_json_len);

    let canonical = unsafe { slice::from_raw_parts(canonical_ptr, canonical_len as usize) };
    let address = match AccountAddress::from_canonical_bytes(canonical) {
        Ok(value) => value,
        Err(err) => {
            return write_account_address_error(err, out_error_json_ptr, out_error_json_len);
        }
    };
    let canonical_hex = match address.canonical_hex() {
        Ok(value) => value,
        Err(err) => {
            return write_account_address_error(err, out_error_json_ptr, out_error_json_len);
        }
    };
    let i105 = match address.to_i105_for_discriminant(network_prefix) {
        Ok(value) => value,
        Err(err) => {
            return write_account_address_error(err, out_error_json_ptr, out_error_json_len);
        }
    };

    unsafe {
        if let Err(code) = write_bytes(out_hex_ptr, out_hex_len, canonical_hex.as_bytes()) {
            return code;
        }
        if let Err(code) = write_bytes(out_i105_ptr, out_i105_len, i105.as_bytes()) {
            return code;
        }
    }
    0
}

unsafe fn read_distid_or_default(
    distid_ptr: *const c_char,
    distid_len: c_ulong,
) -> BridgeResult<String> {
    if distid_len == 0 {
        return Ok(Sm2PublicKey::default_distid());
    }
    if distid_ptr.is_null() {
        return Err(NullPointerError);
    }
    let len = distid_len as usize;
    let slice = unsafe { slice::from_raw_parts(distid_ptr as *const u8, len) };
    let distid = std::str::from_utf8(slice).map_err(|_| BridgeError::Utf8)?;
    Ok(distid.to_owned())
}

struct AssetTxInputs {
    chain_id: ChainId,
    authority: AccountId,
    asset_definition: AssetDefinitionId,
    asset_scope: AssetBalanceScope,
    destination: AccountId,
    quantity: Quantity,
    ttl: Option<NonZeroU64>,
    private_key: PrivateKey,
}

struct AssetInputPointers {
    chain: BridgeTextInput,
    authority: BridgeTextInput,
    asset_definition: BridgeTextInput,
    quantity: BridgeTextInput,
    destination: BridgeTextInput,
    creation_time_ms: u64,
    ttl: (u64, c_uchar),
    nonce: (u32, c_uchar),
    fee_payment: BridgeBytesInput,
    private_key: BridgeBytesInput,
    algorithm_code: u8,
    signed_output: BridgeBytesOutput,
    hash_output: BridgeHashOutput,
}

unsafe fn gather_asset_tx_inputs(
    ptrs: &AssetInputPointers,
    algorithm: Algorithm,
) -> BridgeResult<AssetTxInputs> {
    let chain = unsafe { read_string_bridge(ptrs.chain.0, ptrs.chain.1) }?;
    let authority_str = unsafe { read_string_bridge(ptrs.authority.0, ptrs.authority.1) }?;
    let asset_definition_str =
        unsafe { read_string_bridge(ptrs.asset_definition.0, ptrs.asset_definition.1) }?;
    let quantity_str = unsafe { read_string_bridge(ptrs.quantity.0, ptrs.quantity.1) }?;
    let destination_str = unsafe { read_string_bridge(ptrs.destination.0, ptrs.destination.1) }?;

    if ptrs.private_key.0.is_null() {
        return Err(NullPointerError);
    }
    let key_slice =
        unsafe { slice::from_raw_parts(ptrs.private_key.0, ptrs.private_key.1 as usize) };

    let (asset_definition, asset_scope) =
        parse_asset_definition_with_balance_scope(asset_definition_str)?;

    Ok(AssetTxInputs {
        chain_id: chain.parse().map_err(|_| BridgeError::ChainId)?,
        authority: parse_account_id(authority_str)?,
        asset_definition,
        asset_scope,
        destination: parse_destination(destination_str)?,
        quantity: parse_public_quantity(quantity_str)?,
        ttl: parse_ttl(ptrs.ttl.0, ptrs.ttl.1 != 0)?,
        private_key: parse_private_key_with_algorithm(key_slice, algorithm)?,
    })
}

#[derive(Clone, Copy)]
enum AssetTransactionOperation {
    Transfer,
    Mint,
    Burn,
}

unsafe fn encode_asset_operation_signed_transaction(
    operation: AssetTransactionOperation,
    pointers: AssetInputPointers,
) -> c_int {
    bridge_result_to_code((|| {
        if pointers.signed_output.0.is_null()
            || pointers.signed_output.1.is_null()
            || pointers.hash_output.0.is_null()
        {
            return Err(NullPointerError);
        }
        let algorithm = parse_algorithm_code(pointers.algorithm_code)?;
        let AssetTxInputs {
            chain_id,
            authority,
            asset_definition,
            asset_scope,
            destination,
            quantity,
            ttl,
            private_key,
        } = unsafe { gather_asset_tx_inputs(&pointers, algorithm)? };
        let nonce = parse_nonce(pointers.nonce.0, pointers.nonce.1 != 0)?;
        let asset_id = AssetId::with_scope(
            asset_definition,
            match operation {
                AssetTransactionOperation::Transfer => authority.clone(),
                AssetTransactionOperation::Mint | AssetTransactionOperation::Burn => {
                    destination.clone()
                }
            },
            asset_scope,
        );
        let executable = match operation {
            AssetTransactionOperation::Transfer => Executable::from([InstructionBox::from(
                Transfer::asset_quantity(asset_id, quantity, destination),
            )]),
            AssetTransactionOperation::Mint => Executable::from([InstructionBox::from(
                Mint::asset_quantity(quantity, asset_id),
            )]),
            AssetTransactionOperation::Burn => Executable::from([InstructionBox::from(
                Burn::asset_quantity(quantity, asset_id),
            )]),
        };
        SignedInstructionBridge {
            chain_id,
            authority,
            creation_time_ms: pointers.creation_time_ms,
            ttl,
            fee_payment: unsafe {
                parse_fee_payment_intent_bridge(pointers.fee_payment.0, pointers.fee_payment.1)?
            },
            private_key,
            signed_output: pointers.signed_output,
            hash_output: pointers.hash_output,
        }
        .encode_executable(nonce, executable)
    })())
}

struct ShieldTxInputs {
    chain_id: ChainId,
    authority: AccountId,
    asset_definition: AssetDefinitionId,
    from_account: AccountId,
    amount: Quantity,
    ttl: Option<NonZeroU64>,
    private_key: PrivateKey,
}

struct ShieldInputPointers {
    chain: BridgeTextInput,
    authority: BridgeTextInput,
    asset_definition: BridgeTextInput,
    source: BridgeTextInput,
    amount: BridgeTextInput,
    ttl: (u64, c_uchar),
    private_key: BridgeBytesInput,
}

struct UnshieldTxInputs {
    chain_id: ChainId,
    authority: AccountId,
    asset_definition: AssetDefinitionId,
    destination: AccountId,
    amount: Quantity,
    inputs: Vec<[u8; 32]>,
    proof: ProofAttachment,
    root_hint: Option<[u8; 32]>,
    ttl: Option<NonZeroU64>,
    private_key: PrivateKey,
}

struct UnshieldInputPointers {
    chain: BridgeTextInput,
    authority: BridgeTextInput,
    asset_definition: BridgeTextInput,
    destination: BridgeTextInput,
    amount: BridgeTextInput,
    inputs: BridgeBytesInput,
    proof_json: BridgeTextInput,
    root_hint: BridgeBytesInput,
    ttl: (u64, c_uchar),
    private_key: BridgeBytesInput,
}

struct ZkTransferTxInputs {
    chain_id: ChainId,
    authority: AccountId,
    asset_definition: AssetDefinitionId,
    inputs: Vec<[u8; 32]>,
    outputs: Vec<[u8; 32]>,
    proof: ProofAttachment,
    root_hint: Option<[u8; 32]>,
    ttl: Option<NonZeroU64>,
    private_key: PrivateKey,
}

struct ZkTransferInputPointers {
    chain: BridgeTextInput,
    authority: BridgeTextInput,
    asset_definition: BridgeTextInput,
    inputs: BridgeBytesInput,
    outputs: BridgeBytesInput,
    proof_json: BridgeTextInput,
    root_hint: BridgeBytesInput,
    ttl: (u64, c_uchar),
    private_key: BridgeBytesInput,
}

unsafe fn read_fixed_array<const N: usize>(
    ptr: *const c_uchar,
    len: c_ulong,
    err: BridgeError,
) -> BridgeResult<[u8; N]> {
    if ptr.is_null() {
        return Err(NullPointerError);
    }
    if len as usize != N {
        return Err(err);
    }
    let slice = unsafe { slice::from_raw_parts(ptr, N) };
    let mut out = [0u8; N];
    out.copy_from_slice(slice);
    Ok(out)
}

unsafe fn read_vec_bytes(ptr: *const c_uchar, len: c_ulong) -> BridgeResult<Vec<u8>> {
    if len == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(NullPointerError);
    }
    let slice = unsafe { slice::from_raw_parts(ptr, len as usize) };
    Ok(slice.to_vec())
}

fn build_confidential_encrypted_payload(
    ephemeral: [u8; 32],
    nonce: [u8; 24],
    ciphertext: Vec<u8>,
) -> BridgeResult<ConfidentialEncryptedPayload> {
    let payload = ConfidentialEncryptedPayload::new(ephemeral, nonce, ciphertext);
    payload
        .validate()
        .map_err(|_| BridgeError::ConfidentialPayload)?;
    Ok(payload)
}

fn parse_fixed_32_chunks(
    ptr: *const c_uchar,
    len: c_ulong,
    err: BridgeError,
) -> BridgeResult<Vec<[u8; 32]>> {
    if ptr.is_null() || len == 0 {
        return Err(err);
    }
    if !(len as usize).is_multiple_of(32_usize) {
        return Err(err);
    }
    let slice = unsafe { slice::from_raw_parts(ptr, len as usize) };
    Ok(slice
        .chunks_exact(32)
        .map(|chunk| {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(chunk);
            arr
        })
        .collect())
}

fn parse_unshield_nullifiers(ptr: *const c_uchar, len: c_ulong) -> BridgeResult<Vec<[u8; 32]>> {
    parse_fixed_32_chunks(ptr, len, BridgeError::InvalidNullifiers)
}

unsafe fn parse_optional_root_hint(input: BridgeBytesInput) -> BridgeResult<Option<[u8; 32]>> {
    if input.1 == 0 {
        return Ok(None);
    }
    if input.0.is_null() || input.1 != 32 {
        return Err(BridgeError::InvalidRootHint);
    }
    let mut hint = [0; 32];
    hint.copy_from_slice(unsafe { slice::from_raw_parts(input.0, 32) });
    Ok(Some(hint))
}

unsafe fn gather_shield_tx_inputs(
    ptrs: ShieldInputPointers,
    algorithm: Algorithm,
) -> BridgeResult<ShieldTxInputs> {
    let chain = unsafe { read_string_bridge(ptrs.chain.0, ptrs.chain.1) }?;
    let authority_str = unsafe { read_string_bridge(ptrs.authority.0, ptrs.authority.1) }?;
    let asset_definition_str =
        unsafe { read_string_bridge(ptrs.asset_definition.0, ptrs.asset_definition.1) }?;
    let from_str = unsafe { read_string_bridge(ptrs.source.0, ptrs.source.1) }?;
    let amount_str = unsafe { read_string_bridge(ptrs.amount.0, ptrs.amount.1) }?;

    if ptrs.private_key.0.is_null() {
        return Err(NullPointerError);
    }
    let key_slice =
        unsafe { slice::from_raw_parts(ptrs.private_key.0, ptrs.private_key.1 as usize) };

    Ok(ShieldTxInputs {
        chain_id: chain.parse().map_err(|_| BridgeError::ChainId)?,
        authority: parse_account_id(authority_str)?,
        asset_definition: parse_asset_definition(asset_definition_str)?,
        from_account: parse_account_id(from_str)?,
        amount: parse_public_quantity(amount_str)?,
        ttl: parse_ttl(ptrs.ttl.0, ptrs.ttl.1 != 0)?,
        private_key: parse_private_key_with_algorithm(key_slice, algorithm)?,
    })
}

unsafe fn gather_unshield_tx_inputs(
    ptrs: UnshieldInputPointers,
    algorithm: Algorithm,
) -> BridgeResult<UnshieldTxInputs> {
    let chain = unsafe { read_string_bridge(ptrs.chain.0, ptrs.chain.1) }?;
    let authority_str = unsafe { read_string_bridge(ptrs.authority.0, ptrs.authority.1) }?;
    let asset_definition_str =
        unsafe { read_string_bridge(ptrs.asset_definition.0, ptrs.asset_definition.1) }?;
    let destination_str = unsafe { read_string_bridge(ptrs.destination.0, ptrs.destination.1) }?;
    let amount_str = unsafe { read_string_bridge(ptrs.amount.0, ptrs.amount.1) }?;

    if ptrs.private_key.0.is_null() {
        return Err(NullPointerError);
    }
    let key_slice =
        unsafe { slice::from_raw_parts(ptrs.private_key.0, ptrs.private_key.1 as usize) };

    let chain_id = chain.parse().map_err(|_| BridgeError::ChainId)?;
    let authority = parse_account_id(authority_str)?;
    let asset_definition = parse_asset_definition(asset_definition_str)?;
    let destination = parse_account_id(destination_str)?;
    let amount = parse_public_quantity(amount_str)?;
    let inputs = parse_unshield_nullifiers(ptrs.inputs.0, ptrs.inputs.1)?;
    let proof = parse_proof_attachment_from_json_bytes(ptrs.proof_json.0, ptrs.proof_json.1)?;

    let root_hint = unsafe { parse_optional_root_hint(ptrs.root_hint) }?;

    Ok(UnshieldTxInputs {
        chain_id,
        authority,
        asset_definition,
        destination,
        amount,
        inputs,
        proof,
        root_hint,
        ttl: parse_ttl(ptrs.ttl.0, ptrs.ttl.1 != 0)?,
        private_key: parse_private_key_with_algorithm(key_slice, algorithm)?,
    })
}

unsafe fn gather_zk_transfer_tx_inputs(
    ptrs: ZkTransferInputPointers,
    algorithm: Algorithm,
) -> BridgeResult<ZkTransferTxInputs> {
    let chain = unsafe { read_string_bridge(ptrs.chain.0, ptrs.chain.1) }?;
    let authority_str = unsafe { read_string_bridge(ptrs.authority.0, ptrs.authority.1) }?;
    let asset_definition_str =
        unsafe { read_string_bridge(ptrs.asset_definition.0, ptrs.asset_definition.1) }?;

    if ptrs.private_key.0.is_null() {
        return Err(NullPointerError);
    }
    let key_slice =
        unsafe { slice::from_raw_parts(ptrs.private_key.0, ptrs.private_key.1 as usize) };

    let chain_id = chain.parse().map_err(|_| BridgeError::ChainId)?;
    let authority = parse_account_id(authority_str)?;
    let asset_definition = parse_asset_definition(asset_definition_str)?;
    let inputs =
        parse_fixed_32_chunks(ptrs.inputs.0, ptrs.inputs.1, BridgeError::InvalidNullifiers)?;
    let outputs = parse_fixed_32_chunks(
        ptrs.outputs.0,
        ptrs.outputs.1,
        BridgeError::InvalidNoteCommitment,
    )?;
    let proof = parse_proof_attachment_from_json_bytes(ptrs.proof_json.0, ptrs.proof_json.1)?;

    let root_hint = unsafe { parse_optional_root_hint(ptrs.root_hint) }?;

    Ok(ZkTransferTxInputs {
        chain_id,
        authority,
        asset_definition,
        inputs,
        outputs,
        proof,
        root_hint,
        ttl: parse_ttl(ptrs.ttl.0, ptrs.ttl.1 != 0)?,
        private_key: parse_private_key_with_algorithm(key_slice, algorithm)?,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_confidential_encrypted_payload(
    ephemeral_ptr: *const c_uchar,
    ephemeral_len: c_ulong,
    nonce_ptr: *const c_uchar,
    nonce_len: c_ulong,
    ciphertext_ptr: *const c_uchar,
    ciphertext_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    if ephemeral_ptr.is_null() || nonce_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
        return -1;
    }
    if ephemeral_len != 32 || nonce_len != 24 {
        return -3;
    }
    if ciphertext_len > (u32::MAX as c_ulong) {
        return -2;
    }
    // Safety: caller guarantees buffers are valid for the declared length.
    let mut ephemeral = [0u8; 32];
    ephemeral.copy_from_slice(unsafe { slice::from_raw_parts(ephemeral_ptr, 32) });
    let mut nonce = [0u8; 24];
    nonce.copy_from_slice(unsafe { slice::from_raw_parts(nonce_ptr, 24) });
    let ciphertext = match unsafe { read_vec_bytes(ciphertext_ptr, ciphertext_len) } {
        Ok(ciphertext) => ciphertext,
        Err(NullPointerError) => return -1,
        Err(_) => return -3,
    };
    let payload = match build_confidential_encrypted_payload(ephemeral, nonce, ciphertext) {
        Ok(payload) => payload,
        Err(_) => return -3,
    };
    let ciphertext = payload.ciphertext();
    let mut encoded = Vec::with_capacity(
        1 + payload.ephemeral_pubkey().len() + payload.nonce().len() + ciphertext.len() + 10,
    );
    encoded.push(CONFIDENTIAL_ENCRYPTED_PAYLOAD_V1);
    encoded.extend_from_slice(payload.ephemeral_pubkey());
    encoded.extend_from_slice(payload.nonce());
    encode_varint(ciphertext.len() as u64, &mut encoded);
    encoded.extend_from_slice(ciphertext);
    unsafe { write_bytes(out_ptr, out_len, &encoded) }.map_or_else(|err| err, |_| 0)
}

fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn encode_connect_frame(frame: &proto::ConnectFrameV1) -> Result<Vec<u8>, norito::core::Error> {
    proto::encode_connect_frame_bare(frame)
}

unsafe fn write_connect_frame(
    frame: &proto::ConnectFrameV1,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    allocation_error: c_int,
) -> c_int {
    let bytes = match encode_connect_frame(frame) {
        Ok(bytes) => bytes,
        Err(_) => return ERR_CONNECT_ENCODE,
    };
    unsafe { write_bytes(out_ptr, out_len, &bytes) }.map_or_else(|_| allocation_error, |()| 0)
}

fn decode_connect_frame(bytes: &[u8]) -> Result<proto::ConnectFrameV1, norito::core::Error> {
    proto::decode_connect_frame_bare(bytes)
}

unsafe fn decode_connect_frame_input(
    input: *const c_uchar,
    input_len: c_ulong,
) -> Result<proto::ConnectFrameV1, c_int> {
    let bytes = unsafe { slice::from_raw_parts(input, input_len as usize) };
    decode_connect_frame(bytes).map_err(|_| -2)
}

fn decode_envelope(bytes: &[u8]) -> Result<proto::EnvelopeV1, norito::core::Error> {
    proto::decode_connect_envelope_framed(bytes)
}

unsafe fn decode_envelope_input(
    input: *const c_uchar,
    input_len: c_ulong,
) -> Result<proto::EnvelopeV1, c_int> {
    let bytes = unsafe { slice::from_raw_parts(input, input_len as usize) };
    decode_envelope(bytes).map_err(|_| -2)
}

fn encode_envelope_framed(env: &proto::EnvelopeV1) -> Result<Vec<u8>, norito::core::Error> {
    proto::encode_connect_envelope_framed(env)
}

unsafe fn write_framed_envelope(
    env: &proto::EnvelopeV1,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    allocation_error: c_int,
) -> c_int {
    let bytes = match encode_envelope_framed(env) {
        Ok(bytes) => bytes,
        Err(_) => return ERR_CONNECT_ENCODE,
    };
    unsafe { write_bytes(out_ptr, out_len, &bytes) }.map_or_else(|_| allocation_error, |()| 0)
}

fn decode_signed_transaction(bytes: &[u8]) -> Result<SignedTransaction, norito::core::Error> {
    SignedTransaction::decode_all_versioned(bytes)
        .map_err(|err| norito::core::Error::Message(err.to_string()))
}

fn detached_transaction_hash_hex(bytes: &[u8; 32]) -> JsonValue {
    JsonValue::from(hex::encode(bytes))
}

fn detached_transaction_executable_json(tx: &SignedTransaction) -> BridgeResult<JsonValue> {
    use iroha_data_model::prelude::TransferBox;

    match tx.instructions() {
        Executable::ContractCall(invocation) => {
            let arguments = invocation
                .arguments
                .as_ref()
                .map_or(JsonValue::Null, |record| {
                    JsonValue::from(b64_encode(record.as_bytes()))
                });
            Ok(JsonValue::Object(JsonMap::from_iter([
                ("kind".into(), JsonValue::from("contract_call")),
                (
                    "contract_address".into(),
                    JsonValue::from(invocation.contract_address.to_string()),
                ),
                (
                    "expected_code_hash".into(),
                    JsonValue::from(invocation.expected_code_hash.to_string()),
                ),
                (
                    "entrypoint".into(),
                    JsonValue::from(invocation.entrypoint.clone()),
                ),
                ("arguments_b64".into(), arguments),
            ])))
        }
        Executable::Instructions(instructions) if instructions.len() == 1 => {
            let instruction = instructions.iter().next().ok_or(DetachedScaffoldError)?;
            let transfer_box = instruction
                .as_any()
                .downcast_ref::<TransferBox>()
                .ok_or(DetachedScaffoldError)?;
            let TransferBox::Asset(transfer) = transfer_box else {
                return Err(DetachedScaffoldError);
            };

            let scope = match transfer.source.scope() {
                AssetBalanceScope::Global => JsonValue::Object(JsonMap::from_iter([(
                    "kind".into(),
                    JsonValue::from("global"),
                )])),
                AssetBalanceScope::Dataspace(dataspace_id) => {
                    JsonValue::Object(JsonMap::from_iter([
                        ("kind".into(), JsonValue::from("dataspace")),
                        (
                            "dataspace_id".into(),
                            JsonValue::from(dataspace_id.as_u64()),
                        ),
                    ]))
                }
            };
            Ok(JsonValue::Object(JsonMap::from_iter([
                ("kind".into(), JsonValue::from("asset_transfer")),
                (
                    "asset_definition_id".into(),
                    JsonValue::from(transfer.source.definition().to_string()),
                ),
                ("asset_scope".into(), scope),
                (
                    "source_asset_id".into(),
                    JsonValue::from(transfer.source.canonical_literal()),
                ),
                (
                    "source_account_id".into(),
                    JsonValue::from(transfer.source.account().to_string()),
                ),
                (
                    "destination_account_id".into(),
                    JsonValue::from(transfer.destination.to_string()),
                ),
                (
                    "amount".into(),
                    JsonValue::from(transfer.object.to_string()),
                ),
            ])))
        }
        _ => Err(DetachedScaffoldError),
    }
}

fn inspect_detached_transaction_scaffold(
    bytes: &[u8],
) -> BridgeResult<(SignedTransaction, Vec<u8>)> {
    if bytes.is_empty() || bytes.len() > DETACHED_TRANSACTION_SCAFFOLD_MAX_BYTES {
        return Err(DetachedScaffoldError);
    }
    let tx = decode_signed_transaction(bytes).map_err(|_| DetachedScaffoldError)?;
    if tx.encode_versioned() != bytes {
        return Err(DetachedScaffoldError);
    }

    let signatory = tx
        .authority()
        .try_signatory()
        .ok_or(DetachedScaffoldError)?;
    if signatory.try_algorithm().ok() != Some(Algorithm::Ed25519)
        || tx.signature_count() != 1
        || tx.multisig_signatures().is_some()
        || tx.attachments().is_some()
        || tx.nonce().is_some()
        || iroha_crypto::ed25519_parse_signature(tx.signature().0.payload()).is_err()
    {
        return Err(DetachedScaffoldError);
    }

    let executable = detached_transaction_executable_json(&tx)?;
    let metadata = norito::json::to_value(tx.metadata()).map_err(|_| DetachedScaffoldError)?;
    if !matches!(metadata, JsonValue::Object(_)) {
        return Err(DetachedScaffoldError);
    }
    let payload_signing_hash = iroha_crypto::HashOf::new(tx.payload());
    let entrypoint_hash = tx.hash_as_entrypoint();
    let creation_time_ms =
        u64::try_from(tx.creation_time().as_millis()).map_err(|_| DetachedScaffoldError)?;
    let time_to_live_ms = tx.time_to_live().map_or(Ok(JsonValue::Null), |ttl| {
        u64::try_from(ttl.as_millis())
            .map(JsonValue::from)
            .map_err(|_| DetachedScaffoldError)
    })?;

    let json = JsonValue::Object(JsonMap::from_iter([
        (
            "schema".into(),
            JsonValue::from("iroha.detached_transaction_scaffold.v1"),
        ),
        (
            "payload_signing_hash_hex".into(),
            detached_transaction_hash_hex(payload_signing_hash.as_ref()),
        ),
        (
            "authority".into(),
            JsonValue::from(tx.authority().to_string()),
        ),
        ("chain".into(), JsonValue::from(tx.chain().to_string())),
        ("creation_time_ms".into(), JsonValue::from(creation_time_ms)),
        ("time_to_live_ms".into(), time_to_live_ms),
        ("metadata".into(), metadata),
        (
            "entrypoint_hash_hex".into(),
            detached_transaction_hash_hex(entrypoint_hash.as_ref()),
        ),
        ("executable".into(), executable),
    ]));
    let json = norito::json::to_vec(&json).map_err(|_| DetachedScaffoldError)?;
    if json.len() > DETACHED_TRANSACTION_JSON_MAX_BYTES {
        return Err(DetachedScaffoldError);
    }
    Ok((tx, json))
}

unsafe fn write_detached_transaction_pair(
    first_ptr: *mut *mut c_uchar,
    first_len: *mut c_ulong,
    first: &[u8],
    second_ptr: *mut *mut c_uchar,
    second_len: *mut c_ulong,
    second: &[u8],
) -> BridgeResult<()> {
    clear_required_output(first_ptr, first_len)?;
    clear_required_output(second_ptr, second_len)?;
    if first_ptr == second_ptr || first_len == second_len {
        return Err(NullPointerError);
    }
    unsafe { write_bytes_bridge(first_ptr, first_len, first) }?;
    if let Err(error) = unsafe { write_bytes_bridge(second_ptr, second_len, second) } {
        let allocated = unsafe { *first_ptr };
        connect_norito_free(allocated);
        clear_bridge_output(first_ptr, first_len);
        return Err(error);
    }
    Ok(())
}

/// Inspect and type-bind one exact canonical versioned detached transaction scaffold.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_detached_transaction_scaffold_inspect_v1(
    tx_ptr: *const c_uchar,
    tx_len: c_ulong,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_json_ptr, out_json_len)?;
        let tx_len = usize::try_from(tx_len).map_err(|_| DetachedScaffoldError)?;
        if tx_ptr.is_null() || tx_len == 0 || tx_len > DETACHED_TRANSACTION_SCAFFOLD_MAX_BYTES {
            return Err(DetachedScaffoldError);
        }
        let bytes = unsafe { slice::from_raw_parts(tx_ptr, tx_len) };
        let (_, json) = inspect_detached_transaction_scaffold(bytes)?;
        unsafe { write_bytes_bridge(out_json_ptr, out_json_len, &json) }
    })())
}

/// Replace a detached scaffold's sole signature with one verified Ed25519 signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_detached_transaction_scaffold_finalize_ed25519_v1(
    tx_ptr: *const c_uchar,
    tx_len: c_ulong,
    public_key_ptr: *const c_uchar,
    public_key_len: c_ulong,
    signature_ptr: *const c_uchar,
    signature_len: c_ulong,
    out_signed_tx_ptr: *mut *mut c_uchar,
    out_signed_tx_len: *mut c_ulong,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_signed_tx_ptr, out_signed_tx_len);
    clear_bridge_output(out_json_ptr, out_json_len);
    bridge_result_to_code((|| {
        if out_signed_tx_ptr.is_null()
            || out_signed_tx_len.is_null()
            || out_json_ptr.is_null()
            || out_json_len.is_null()
        {
            return Err(NullPointerError);
        }
        let tx_len = usize::try_from(tx_len).map_err(|_| DetachedScaffoldError)?;
        if tx_ptr.is_null() || tx_len == 0 || tx_len > DETACHED_TRANSACTION_SCAFFOLD_MAX_BYTES {
            return Err(DetachedScaffoldError);
        }
        if public_key_ptr.is_null() || public_key_len != 32 {
            return Err(DetachedSignatureError);
        }
        if signature_ptr.is_null() || signature_len != 64 {
            return Err(DetachedSignatureError);
        }

        let scaffold = unsafe { slice::from_raw_parts(tx_ptr, tx_len) };
        let (tx, _) = inspect_detached_transaction_scaffold(scaffold)?;
        let public_key_bytes = unsafe { slice::from_raw_parts(public_key_ptr, 32) };
        let public_key = PublicKey::from_bytes(Algorithm::Ed25519, public_key_bytes)
            .map_err(|_| DetachedSignatureError)?;
        if tx.authority().try_signatory() != Some(&public_key) {
            return Err(DetachedSignatureError);
        }
        let signature_bytes = unsafe { slice::from_raw_parts(signature_ptr, 64) };
        let signature = iroha_crypto::ed25519_parse_signature(signature_bytes)
            .map_err(|_| DetachedSignatureError)?;

        let payload = norito::codec::encode_adaptive(tx.payload());
        let signed = TransactionBuilder::decode_payload(&payload)
            .map_err(|_| DetachedScaffoldError)?
            .build_with_signature(signature);
        signed
            .verify_signature()
            .map_err(|_| DetachedSignatureError)?;
        let signed_bytes = signed.encode_versioned();
        let payload_signing_hash = iroha_crypto::HashOf::new(signed.payload());
        let transaction_hash = signed.hash();
        let entrypoint_hash = signed.hash_as_entrypoint();
        let json = JsonValue::Object(JsonMap::from_iter([
            (
                "schema".into(),
                JsonValue::from("iroha.detached_transaction_finalization.v1"),
            ),
            (
                "payload_signing_hash_hex".into(),
                detached_transaction_hash_hex(payload_signing_hash.as_ref()),
            ),
            (
                "transaction_hash_hex".into(),
                detached_transaction_hash_hex(transaction_hash.as_ref()),
            ),
            (
                "entrypoint_hash_hex".into(),
                detached_transaction_hash_hex(entrypoint_hash.as_ref()),
            ),
        ]));
        let json = norito::json::to_vec(&json).map_err(|_| DetachedScaffoldError)?;
        unsafe {
            write_detached_transaction_pair(
                out_signed_tx_ptr,
                out_signed_tx_len,
                &signed_bytes,
                out_json_ptr,
                out_json_len,
                &json,
            )
        }
    })())
}

#[derive(Debug, norito::Encode, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct ConnectAccountOnboardingPlanRequestV1 {
    version: u8,
    alias: String,
    account_id: String,
    permissions: Vec<String>,
}

#[derive(Debug, norito::Encode, norito::JsonSerialize, norito::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct ConnectAccountOnboardingPlanBodyV1 {
    version: u8,
    request: ConnectAccountOnboardingPlanRequestV1,
    authority: AccountId,
    chain_id: ChainId,
    anchor: iroha_data_model::alias_setup::AliasPlanAnchorV1,
    resource: iroha_data_model::alias_setup::AliasPlanResourceV1,
    acquisition: iroha_data_model::alias_setup::AliasLeaseAcquisitionV1,
    quote_guard: iroha_data_model::alias_setup::AliasQuoteGuardV1,
    instructions: Vec<iroha_data_model::alias_setup::AliasFramedInstructionV1>,
    #[norito(default)]
    owner_auto_renew_instruction: Option<iroha_data_model::alias_setup::AliasFramedInstructionV1>,
    valid_until_ms: u64,
}

#[doc = "Encode an exact sponsored-onboarding plan body from its typed JSON form.\n\nThe returned buffer is the bare canonical Norito encoding committed by the\nV1 receipt hash. Callers release it with [`connect_norito_free`]."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_account_onboarding_plan_body_v1(
    json_ptr: *const c_uchar,
    json_len: c_ulong,
    out_body_ptr: *mut *mut c_uchar,
    out_body_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_body_ptr, out_body_len);
    bridge_result_to_code((|| {
        if out_body_ptr.is_null() || out_body_len.is_null() {
            return Err(NullPointerError);
        }
        let json_len = usize::try_from(json_len).map_err(|_| BridgeError::AccountOnboardingBody)?;
        if json_len == 0 || json_len > DETACHED_TRANSACTION_JSON_MAX_BYTES || json_ptr.is_null() {
            return Err(BridgeError::AccountOnboardingBody);
        }
        let input = unsafe { slice::from_raw_parts(json_ptr, json_len) };
        let body: ConnectAccountOnboardingPlanBodyV1 =
            norito::json::from_slice(input).map_err(|_| BridgeError::AccountOnboardingBody)?;
        if body.version != 1 || body.request.version != 1 {
            return Err(BridgeError::AccountOnboardingBody);
        }
        use norito::codec::Encode as _;
        let encoded = body.encode();
        if encoded.is_empty() {
            return Err(BridgeError::AccountOnboardingBody);
        }
        unsafe { write_bytes_bridge(out_body_ptr, out_body_len, &encoded) }
    })())
}

fn alias_instruction_json(instruction: &InstructionBox, wire_id: &str) -> BridgeResult<Vec<u8>> {
    use iroha_data_model::isi::alias_setup::{
        CompareAndSetPrimaryAccountAlias, ConfigureAliasAutoRenew, EnsureAlias, RebindAccountAlias,
        RenewAliasLease,
    };

    let value = match wire_id {
        EnsureAlias::WIRE_ID => norito::json::to_value(
            instruction
                .as_any()
                .downcast_ref::<EnsureAlias>()
                .ok_or(AliasInstructionError)?,
        ),
        RenewAliasLease::WIRE_ID => norito::json::to_value(
            instruction
                .as_any()
                .downcast_ref::<RenewAliasLease>()
                .ok_or(AliasInstructionError)?,
        ),
        ConfigureAliasAutoRenew::WIRE_ID => norito::json::to_value(
            instruction
                .as_any()
                .downcast_ref::<ConfigureAliasAutoRenew>()
                .ok_or(AliasInstructionError)?,
        ),
        // These lifecycle operations are registry-validated and canonically
        // re-encoded even though the current Swift setup planner does not need
        // their typed payloads.
        RebindAccountAlias::WIRE_ID => {
            instruction
                .as_any()
                .downcast_ref::<RebindAccountAlias>()
                .ok_or(AliasInstructionError)?;
            Ok(JsonValue::Null)
        }
        CompareAndSetPrimaryAccountAlias::WIRE_ID => {
            instruction
                .as_any()
                .downcast_ref::<CompareAndSetPrimaryAccountAlias>()
                .ok_or(AliasInstructionError)?;
            Ok(JsonValue::Null)
        }
        _ => return Err(AliasInstructionError),
    }
    .map_err(|_| AliasInstructionError)?;
    let envelope = JsonValue::Object(JsonMap::from_iter([
        (
            "schema".into(),
            JsonValue::from("iroha.alias_instruction_round_trip.v1"),
        ),
        ("wire_id".into(), JsonValue::from(wire_id)),
        ("instruction".into(), value),
    ]));
    norito::json::to_vec(&envelope).map_err(|_| AliasInstructionError)
}

#[doc = "Registry-decode and canonically re-encode one alias instruction frame.\n\nThe frame is accepted only under its exact stable alias wire ID. The first\noutput is the complete canonical Norito frame; the second is a bounded JSON\nenvelope carrying the decoded typed payload for Swift-side request binding.\nBoth outputs are released with [`connect_norito_free`]."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_alias_instruction_round_trip_v1(
    wire_id_ptr: *const c_uchar,
    wire_id_len: c_ulong,
    framed_payload_ptr: *const c_uchar,
    framed_payload_len: c_ulong,
    out_framed_payload_ptr: *mut *mut c_uchar,
    out_framed_payload_len: *mut c_ulong,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_framed_payload_ptr, out_framed_payload_len);
    clear_bridge_output(out_json_ptr, out_json_len);
    bridge_result_to_code((|| {
        let wire_id_len = usize::try_from(wire_id_len).map_err(|_| AliasInstructionError)?;
        let framed_payload_len =
            usize::try_from(framed_payload_len).map_err(|_| AliasInstructionError)?;
        if wire_id_ptr.is_null()
            || wire_id_len == 0
            || wire_id_len > 256
            || framed_payload_ptr.is_null()
            || framed_payload_len == 0
            || framed_payload_len > DETACHED_TRANSACTION_SCAFFOLD_MAX_BYTES
        {
            return Err(AliasInstructionError);
        }
        let wire_id_bytes = unsafe { slice::from_raw_parts(wire_id_ptr, wire_id_len) };
        let wire_id = std::str::from_utf8(wire_id_bytes).map_err(|_| AliasInstructionError)?;
        let framed_payload =
            unsafe { slice::from_raw_parts(framed_payload_ptr, framed_payload_len) };
        let instruction = decode_instruction_from_pair(wire_id, framed_payload)
            .map_err(|_| AliasInstructionError)?;
        let (canonical_wire_id, canonical_frame) =
            framed_instruction_payload(&instruction).ok_or(AliasInstructionError)?;
        if canonical_wire_id != wire_id || canonical_frame.is_empty() {
            return Err(AliasInstructionError);
        }
        let json = alias_instruction_json(&instruction, wire_id)?;
        if json.is_empty() || json.len() > DETACHED_TRANSACTION_JSON_MAX_BYTES {
            return Err(AliasInstructionError);
        }
        unsafe {
            write_detached_transaction_pair(
                out_framed_payload_ptr,
                out_framed_payload_len,
                &canonical_frame,
                out_json_ptr,
                out_json_len,
                &json,
            )
        }
    })())
}

/// Canonicalize strict JSON and return BLAKE3 over the exact canonical bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_canonical_json_blake3_v1(
    json_ptr: *const c_uchar,
    json_len: c_ulong,
    out_canonical_json_ptr: *mut *mut c_uchar,
    out_canonical_json_len: *mut c_ulong,
    out_hash_ptr: *mut c_uchar,
    out_hash_len: c_ulong,
) -> c_int {
    clear_bridge_output(out_canonical_json_ptr, out_canonical_json_len);
    bridge_result_to_code((|| {
        if out_canonical_json_ptr.is_null()
            || out_canonical_json_len.is_null()
            || out_hash_ptr.is_null()
        {
            return Err(NullPointerError);
        }
        if out_hash_len != 32 {
            return Err(BridgeError::HashOutBuffer);
        }
        unsafe { ptr::write_bytes(out_hash_ptr, 0, 32) };
        let json_len = usize::try_from(json_len).map_err(|_| BridgeError::CanonicalJson)?;
        if json_len > DETACHED_TRANSACTION_JSON_MAX_BYTES {
            return Err(BridgeError::CanonicalJson);
        }
        let canonical = if json_len == 0 {
            Vec::new()
        } else {
            if json_ptr.is_null() {
                return Err(NullPointerError);
            }
            let input = unsafe { slice::from_raw_parts(json_ptr, json_len) };
            let value =
                norito::json::from_slice_value(input).map_err(|_| BridgeError::CanonicalJson)?;
            norito::json::to_vec(&value).map_err(|_| BridgeError::CanonicalJson)?
        };
        let digest = blake3_hash(&canonical);
        unsafe { write_bytes_bridge(out_canonical_json_ptr, out_canonical_json_len, &canonical) }?;
        unsafe { ptr::copy_nonoverlapping(digest.as_bytes().as_ptr(), out_hash_ptr, 32) };
        Ok(())
    })())
}

fn validation_fee_is_canonical_iroha_hash(value: &[u8; 32]) -> bool {
    value[31] & 1 == 1
}

fn validation_fee_current_policy_proof_request_v1(
    trusted_checkpoint_height: u64,
    trusted_checkpoint_context_id: [u8; 32],
) -> BridgeResult<Vec<u8>> {
    if trusted_checkpoint_height == 0
        || !validation_fee_is_canonical_iroha_hash(&trusted_checkpoint_context_id)
    {
        return Err(ValidationFeeProofError);
    }
    norito::to_bytes(&ValidationFeeCurrentPolicyProofRequestV1 {
        version: VALIDATION_FEE_POLICY_PROOF_VERSION_V1,
        trusted_checkpoint_height,
    })
    .map_err(|_| ValidationFeeProofError)
}

fn validation_fee_current_policy_proof_verify_v1(
    proof_archive: &[u8],
    chain_id: ChainId,
    bound_genesis_hash: [u8; 32],
    policy_chain_genesis_hash: [u8; 32],
    trusted_checkpoint_height: u64,
    trusted_checkpoint_context_id: [u8; 32],
) -> BridgeResult<Vec<u8>> {
    if proof_archive.is_empty()
        || proof_archive.len() > VALIDATION_FEE_POLICY_PROOF_MAX_RESPONSE_BYTES
        || !validation_fee_is_canonical_iroha_hash(&bound_genesis_hash)
        || !validation_fee_is_canonical_iroha_hash(&policy_chain_genesis_hash)
        || !validation_fee_is_canonical_iroha_hash(&trusted_checkpoint_context_id)
    {
        return Err(ValidationFeeProofError);
    }
    let proof: ValidationFeeCurrentPolicyProofV1 =
        decode_from_bytes(proof_archive).map_err(|_| ValidationFeeProofError)?;
    let canonical = norito::to_bytes(&proof).map_err(|_| ValidationFeeProofError)?;
    if canonical != proof_archive {
        return Err(ValidationFeeProofError);
    }
    let projection = proof
        .verify_with_immutable_binding(
            chain_id,
            bound_genesis_hash,
            policy_chain_genesis_hash,
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )
        .map_err(|_| ValidationFeeProofError)?;
    let json = norito::json::to_vec(&projection).map_err(|_| ValidationFeeProofError)?;
    if json.is_empty() || json.len() > DETACHED_TRANSACTION_JSON_MAX_BYTES {
        return Err(ValidationFeeProofError);
    }
    Ok(json)
}

#[doc = "Encode the exact Norito request body for one bounded current-policy proof page.\n\nThe checkpoint context is validated here for API symmetry with the proof\nverifier but is intentionally not serialized: Torii's frozen V1 request\ncontains only the layout version and checkpoint height."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_validation_fee_current_policy_proof_request_v1(
    trusted_checkpoint_height: u64,
    trusted_checkpoint_context_id_ptr: *const c_uchar,
    trusted_checkpoint_context_id_len: c_ulong,
    out_request_ptr: *mut *mut c_uchar,
    out_request_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_request_ptr, out_request_len);
    bridge_result_to_code((|| {
        clear_required_output(out_request_ptr, out_request_len)?;
        let trusted_checkpoint_context_id = unsafe {
            read_fixed_array::<32>(
                trusted_checkpoint_context_id_ptr,
                trusted_checkpoint_context_id_len,
                ValidationFeeProofError,
            )
        }?;
        let request = validation_fee_current_policy_proof_request_v1(
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )?;
        unsafe { write_bytes_bridge(out_request_ptr, out_request_len, &request) }
    })())
}

#[doc = "Locally verify one canonical proof page and return bounded canonical JSON.\n\nVerification binds the full registry to finality, the synthetic ordinary\nwrite, the exact chain id, every policy's deployment genesis, policy\nversion one's hash, and the caller's durable checkpoint."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_validation_fee_current_policy_proof_verify_v1(
    proof_norito_ptr: *const c_uchar,
    proof_norito_len: c_ulong,
    chain_id_ptr: *const c_uchar,
    chain_id_len: c_ulong,
    bound_genesis_hash_ptr: *const c_uchar,
    bound_genesis_hash_len: c_ulong,
    policy_chain_genesis_hash_ptr: *const c_uchar,
    policy_chain_genesis_hash_len: c_ulong,
    trusted_checkpoint_height: u64,
    trusted_checkpoint_context_id_ptr: *const c_uchar,
    trusted_checkpoint_context_id_len: c_ulong,
    out_projection_json_ptr: *mut *mut c_uchar,
    out_projection_json_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_projection_json_ptr, out_projection_json_len);
    bridge_result_to_code((|| {
        clear_required_output(out_projection_json_ptr, out_projection_json_len)?;
        let proof_len = usize::try_from(proof_norito_len).map_err(|_| ValidationFeeProofError)?;
        let chain_id_len = usize::try_from(chain_id_len).map_err(|_| ValidationFeeProofError)?;
        if proof_norito_ptr.is_null()
            || proof_len == 0
            || proof_len > VALIDATION_FEE_POLICY_PROOF_MAX_RESPONSE_BYTES
            || chain_id_ptr.is_null()
            || chain_id_len == 0
            || chain_id_len > 256
        {
            return Err(ValidationFeeProofError);
        }
        let proof = unsafe { slice::from_raw_parts(proof_norito_ptr, proof_len) };
        let chain_id_bytes = unsafe { slice::from_raw_parts(chain_id_ptr, chain_id_len) };
        let chain_id = std::str::from_utf8(chain_id_bytes)
            .map_err(|_| ValidationFeeProofError)?
            .parse::<ChainId>()
            .map_err(|_| ValidationFeeProofError)?;
        let bound_genesis_hash = unsafe {
            read_fixed_array::<32>(
                bound_genesis_hash_ptr,
                bound_genesis_hash_len,
                ValidationFeeProofError,
            )
        }?;
        let policy_chain_genesis_hash = unsafe {
            read_fixed_array::<32>(
                policy_chain_genesis_hash_ptr,
                policy_chain_genesis_hash_len,
                ValidationFeeProofError,
            )
        }?;
        let trusted_checkpoint_context_id = unsafe {
            read_fixed_array::<32>(
                trusted_checkpoint_context_id_ptr,
                trusted_checkpoint_context_id_len,
                ValidationFeeProofError,
            )
        }?;
        let projection = validation_fee_current_policy_proof_verify_v1(
            proof,
            chain_id,
            bound_genesis_hash,
            policy_chain_genesis_hash,
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )?;
        unsafe {
            write_bytes_bridge(
                out_projection_json_ptr,
                out_projection_json_len,
                &projection,
            )
        }
    })())
}

fn signed_transaction_bridge_debug_json(tx: &SignedTransaction) -> JsonValue {
    use iroha_data_model::prelude::TransferBox;

    let mut transfer_asset_scopes = Vec::new();
    for instruction in tx.instructions().explicit_instructions() {
        let Some(transfer_box) = instruction.as_any().downcast_ref::<TransferBox>() else {
            continue;
        };
        let TransferBox::Asset(transfer) = transfer_box else {
            continue;
        };

        let mut scope = JsonMap::new();
        scope.insert("instruction".into(), JsonValue::from("transfer_asset"));
        scope.insert(
            "source_asset_definition_id".into(),
            JsonValue::from(transfer.source.definition().to_string()),
        );
        match transfer.source.scope() {
            AssetBalanceScope::Global => {
                scope.insert("source_scope".into(), JsonValue::from("global"));
            }
            AssetBalanceScope::Dataspace(dataspace_id) => {
                scope.insert("source_scope".into(), JsonValue::from("dataspace"));
                scope.insert(
                    "source_dataspace_id".into(),
                    JsonValue::from(dataspace_id.as_u64()),
                );
            }
        }
        transfer_asset_scopes.push(JsonValue::Object(scope));
    }

    JsonValue::Object(JsonMap::from_iter([(
        "transfer_asset_scopes".into(),
        JsonValue::Array(transfer_asset_scopes),
    )]))
}

#[allow(clippy::too_many_arguments)]
fn encode_asset_transaction_with_nonce_and_metadata<F>(
    chain_id: ChainId,
    authority: AccountId,
    creation_time_ms: u64,
    ttl_option: Option<NonZeroU64>,
    nonce_option: Option<NonZeroU32>,
    fee_payment: FeePaymentIntent,
    metadata: Metadata,
    private_key: PrivateKey,
    build_executable: F,
) -> BridgeResult<(Vec<u8>, [u8; 32])>
where
    F: FnOnce() -> Executable,
{
    let ttl_duration = ttl_option.map(|ttl| Duration::from_millis(ttl.get()));
    let mut builder = TransactionBuilder::new(chain_id, authority, fee_payment);
    builder = builder.with_executable(build_executable());
    if !metadata.is_empty() {
        builder = builder.with_metadata(metadata);
    }
    if let Some(ttl) = ttl_duration {
        builder.set_ttl(ttl);
    }
    if let Some(nonce) = nonce_option {
        builder.set_nonce(nonce);
    }
    builder.set_creation_time(Duration::from_millis(creation_time_ms));
    let signed = builder
        .try_sign(&private_key)
        .map_err(|_| BridgeError::TransactionSign)?;
    let signed_bytes = signed.encode_versioned();
    let mut hash = [0u8; 32];
    hash.copy_from_slice(signed.hash().as_ref());
    Ok((signed_bytes, hash))
}

fn encode_instruction_transaction(
    chain_id: ChainId,
    authority: AccountId,
    creation_time_ms: u64,
    ttl_option: Option<NonZeroU64>,
    fee_payment: FeePaymentIntent,
    private_key: PrivateKey,
    instruction: InstructionBox,
) -> BridgeResult<(Vec<u8>, [u8; 32])> {
    encode_asset_transaction_with_nonce_and_metadata(
        chain_id,
        authority,
        creation_time_ms,
        ttl_option,
        None,
        fee_payment,
        Metadata::default(),
        private_key,
        move || Executable::from([instruction]),
    )
}

type BridgeTextInput = (*const c_char, c_ulong);
type BridgeBytesInput = (*const c_uchar, c_ulong);
type BridgeBytesOutput = (*mut *mut c_uchar, *mut c_ulong);
type BridgeHashOutput = (*mut c_uchar, c_ulong);

struct SignedInstructionBridge {
    chain_id: ChainId,
    authority: AccountId,
    creation_time_ms: u64,
    ttl: Option<NonZeroU64>,
    fee_payment: FeePaymentIntent,
    private_key: PrivateKey,
    signed_output: BridgeBytesOutput,
    hash_output: BridgeHashOutput,
}

impl SignedInstructionBridge {
    #[allow(clippy::too_many_arguments)]
    unsafe fn read(
        chain: BridgeTextInput,
        authority: BridgeTextInput,
        creation_time_ms: u64,
        ttl: (u64, c_uchar),
        fee_payment: BridgeBytesInput,
        private_key: BridgeBytesInput,
        algorithm_code: u8,
        signed_output: BridgeBytesOutput,
        hash_output: BridgeHashOutput,
    ) -> BridgeResult<Self> {
        if signed_output.0.is_null()
            || signed_output.1.is_null()
            || hash_output.0.is_null()
            || private_key.0.is_null()
        {
            return Err(NullPointerError);
        }
        let algorithm = parse_algorithm_code(algorithm_code)?;
        let chain_id = unsafe { read_string_bridge(chain.0, chain.1) }?
            .parse()
            .map_err(|_| BridgeError::ChainId)?;
        let authority = parse_account_id(unsafe { read_string_bridge(authority.0, authority.1) }?)?;
        let ttl = parse_ttl(ttl.0, ttl.1 != 0)?;
        let key_bytes = unsafe { slice::from_raw_parts(private_key.0, private_key.1 as usize) };
        let private_key = parse_private_key_with_algorithm(key_bytes, algorithm)?;
        let fee_payment = unsafe { parse_fee_payment_intent_bridge(fee_payment.0, fee_payment.1) }?;
        Ok(Self {
            chain_id,
            authority,
            creation_time_ms,
            ttl,
            fee_payment,
            private_key,
            signed_output,
            hash_output,
        })
    }

    fn encode_instruction(self, instruction: InstructionBox) -> BridgeResult<()> {
        let (signed, hash) = encode_instruction_transaction(
            self.chain_id,
            self.authority,
            self.creation_time_ms,
            self.ttl,
            self.fee_payment,
            self.private_key,
            instruction,
        )?;
        write_hash(self.hash_output.0, self.hash_output.1, &hash)?;
        unsafe { write_bytes_bridge(self.signed_output.0, self.signed_output.1, &signed) }
    }

    fn encode_executable(
        self,
        nonce: Option<NonZeroU32>,
        executable: Executable,
    ) -> BridgeResult<()> {
        let (signed, hash) = encode_asset_transaction_with_nonce_and_metadata(
            self.chain_id,
            self.authority,
            self.creation_time_ms,
            self.ttl,
            nonce,
            self.fee_payment,
            Metadata::default(),
            self.private_key,
            || executable,
        )?;
        write_hash(self.hash_output.0, self.hash_output.1, &hash)?;
        unsafe { write_bytes_bridge(self.signed_output.0, self.signed_output.1, &signed) }
    }
}

fn b64_encode(bytes: &[u8]) -> String {
    let eng = b64gp::STANDARD;
    let len = bytes.len().div_ceil(3) * 4;
    let mut out = vec![0u8; len];
    let wrote = eng.encode_slice(bytes, &mut out).expect("encode");
    out.truncate(wrote);
    String::from_utf8(out).expect("utf8")
}

fn json_object(pairs: impl IntoIterator<Item = (&'static str, JsonValue)>) -> JsonValue {
    let mut map = JsonMap::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    JsonValue::Object(map)
}

unsafe fn write_json_value_bridge(
    value: &JsonValue,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
    serialization_error: c_int,
    allocation_error: c_int,
) -> c_int {
    let bytes = match norito::json::to_vec(value) {
        Ok(bytes) => bytes,
        Err(_) => return serialization_error,
    };
    unsafe { write_bytes(out_ptr, out_len, &bytes) }.map_or_else(|_| allocation_error, |()| 0)
}

fn json_string_array(values: &[String]) -> JsonValue {
    JsonValue::Array(values.iter().map(|s| JsonValue::from(s.as_str())).collect())
}

fn json_option_string_array(values: &Option<Vec<String>>) -> JsonValue {
    match values {
        Some(list) => json_string_array(list),
        None => JsonValue::Null,
    }
}

fn connect_permissions_json(permissions: Option<&proto::PermissionsV1>) -> JsonValue {
    permissions.map_or_else(
        || json_object([]),
        |permissions| {
            json_object([
                ("methods", json_string_array(&permissions.methods)),
                ("events", json_string_array(&permissions.events)),
                (
                    "resources",
                    json_option_string_array(&permissions.resources),
                ),
            ])
        },
    )
}

fn bool_to_u8(value: bool) -> u8 {
    if value { 1 } else { 0 }
}

fn option_to_ffi(value: Option<usize>) -> (u64, u8) {
    match value {
        Some(v) => (v as u64, 1),
        None => (0, 0),
    }
}

fn parse_connect_wallet_signature_algorithm_label(alg_str: &str) -> Result<Algorithm, c_int> {
    let normalized = alg_str.trim();
    if normalized.is_empty() || !normalized.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        return Err(-8);
    }
    if normalized.eq_ignore_ascii_case("ed25519") {
        return Ok(Algorithm::Ed25519);
    }
    Err(-8)
}

fn connect_wallet_signature_from_algorithm_bytes(
    algorithm: Algorithm,
    signature: &[u8],
) -> Option<proto::WalletSignatureV1> {
    connect_signature_from_algorithm_bytes(algorithm, signature)
        .map(|signature| proto::WalletSignatureV1::new(algorithm, signature))
}

fn connect_signature_from_algorithm_bytes(
    algorithm: Algorithm,
    signature: &[u8],
) -> Option<Signature> {
    match algorithm {
        Algorithm::Ed25519 => iroha_crypto::ed25519_parse_signature(signature).ok(),
        Algorithm::MlDsa => iroha_crypto::mldsa65_parse_signature(signature).ok(),
        _ => Signature::try_from_bytes(signature).ok(),
    }
}

unsafe fn parse_algorithm_cstr(
    alg_ptr: *const c_char,
    alg_len: c_ulong,
) -> Result<Algorithm, c_int> {
    if alg_ptr.is_null() {
        return Err(-6);
    }
    let bytes = unsafe { std::slice::from_raw_parts(alg_ptr as *const u8, alg_len as usize) };
    let alg_str = std::str::from_utf8(bytes).map_err(|_| -7)?;
    parse_connect_wallet_signature_algorithm_label(alg_str)
}

unsafe fn parse_permissions_bytes(
    permissions_ptr: *const u8,
    permissions_len: c_ulong,
) -> Result<Option<proto::PermissionsV1>, c_int> {
    if permissions_ptr.is_null() || permissions_len == 0 {
        return Ok(None);
    }
    let json = unsafe { std::slice::from_raw_parts(permissions_ptr, permissions_len as usize) };
    if json.is_empty() {
        return Ok(None);
    }
    let val = norito::json::from_slice::<JsonValue>(json).map_err(|_| -4)?;
    match val {
        JsonValue::Null => Ok(None),
        JsonValue::Object(map) => {
            let methods = map
                .get("methods")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_else(Vec::new);
            let events = map
                .get("events")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_else(Vec::new);
            let resources = map.get("resources").and_then(|v| v.as_array()).map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            });
            Ok(Some(proto::PermissionsV1 {
                methods,
                events,
                resources,
            }))
        }
        _ => Ok(None),
    }
}

unsafe fn parse_app_meta_bytes(
    app_meta_ptr: *const u8,
    app_meta_len: c_ulong,
) -> Result<Option<proto::AppMeta>, c_int> {
    if app_meta_ptr.is_null() || app_meta_len == 0 {
        return Ok(None);
    }
    let json = unsafe { std::slice::from_raw_parts(app_meta_ptr, app_meta_len as usize) };
    if json.is_empty() {
        return Ok(None);
    }
    let val = norito::json::from_slice::<JsonValue>(json).map_err(|_| -4)?;
    match val {
        JsonValue::Null => Ok(None),
        JsonValue::Object(map) => {
            let name = map
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let Some(name) = name else {
                return Ok(None);
            };
            let url = map
                .get("url")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let icon_hash = map
                .get("icon_hash")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            Ok(Some(proto::AppMeta {
                name: name.to_string(),
                url,
                icon_hash,
            }))
        }
        _ => Ok(None),
    }
}

unsafe fn parse_proof_bytes(
    proof_ptr: *const u8,
    proof_len: c_ulong,
) -> Result<Option<proto::SignInProofV1>, c_int> {
    if proof_ptr.is_null() || proof_len == 0 {
        return Ok(None);
    }
    let json = unsafe { std::slice::from_raw_parts(proof_ptr, proof_len as usize) };
    if json.is_empty() {
        return Ok(None);
    }
    let val = norito::json::from_slice::<JsonValue>(json).map_err(|_| -4)?;
    match val {
        JsonValue::Null => Ok(None),
        JsonValue::Object(map) => {
            let domain = map
                .get("domain")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let uri = map
                .get("uri")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let statement = map
                .get("statement")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let issued_at = map
                .get("issued_at")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let nonce = map
                .get("nonce")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Ok(Some(proto::SignInProofV1 {
                domain,
                uri,
                statement,
                issued_at,
                nonce,
            }))
        }
        _ => Ok(None),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_ciphertext_frame(
    sid_ptr: *const c_uchar,  // 32 bytes
    dir: c_uchar,             // 0 = AppToWallet, 1 = WalletToApp
    seq: u64,                 // little-endian in header
    aead_ptr: *const c_uchar, // ChaChaPoly combined (ct||tag)
    aead_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sid_ptr.is_null() || aead_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let aead = std::slice::from_raw_parts(aead_ptr, aead_len as usize);
        let (sid_arr, dir) = match connect_frame_identity(sid_ptr, dir, -2) {
            Ok(identity) => identity,
            Err(code) => return code,
        };

        let ct = proto::ConnectCiphertextV1 {
            dir,
            aead: aead.to_vec(),
        };
        let frame = proto::ConnectFrameV1 {
            sid: sid_arr,
            dir,
            seq,
            kind: proto::FrameKind::Ciphertext(ct),
        };
        write_connect_frame(&frame, out_ptr, out_len, -4)
    }
}

fn read_32_bytes(ptr: *const c_uchar) -> Result<[u8; 32], c_int> {
    if ptr.is_null() {
        return Err(-1);
    }
    let slice = unsafe { slice::from_raw_parts(ptr, 32) };
    let mut out = [0u8; 32];
    out.copy_from_slice(slice);
    Ok(out)
}

fn connect_direction(raw: c_uchar, error: c_int) -> Result<proto::Dir, c_int> {
    match raw {
        0 => Ok(proto::Dir::AppToWallet),
        1 => Ok(proto::Dir::WalletToApp),
        _ => Err(error),
    }
}

fn connect_frame_identity(
    sid_ptr: *const c_uchar,
    direction: c_uchar,
    direction_error: c_int,
) -> Result<([u8; 32], proto::Dir), c_int> {
    Ok((
        read_32_bytes(sid_ptr)?,
        connect_direction(direction, direction_error)?,
    ))
}

unsafe fn write_control_frame(
    identity: (*const c_uchar, c_uchar, c_int),
    seq: u64,
    control: proto::ConnectControlV1,
    output: (*mut *mut c_uchar, *mut c_ulong),
    encode_error: c_int,
) -> c_int {
    let (sid, dir) = match connect_frame_identity(identity.0, identity.1, identity.2) {
        Ok(identity) => identity,
        Err(code) => return code,
    };
    let frame = proto::ConnectFrameV1 {
        sid,
        dir,
        seq,
        kind: proto::FrameKind::Control(control),
    };
    unsafe { write_connect_frame(&frame, output.0, output.1, encode_error) }
}

unsafe fn decode_control_input(
    input: (*const c_uchar, c_ulong),
    kind_error: c_int,
) -> Result<proto::ConnectControlV1, c_int> {
    if input.0.is_null() {
        return Err(-1);
    }
    let frame = unsafe { decode_connect_frame_input(input.0, input.1) }?;
    match frame.kind {
        proto::FrameKind::Control(control) => Ok(control),
        proto::FrameKind::Ciphertext(_) => Err(kind_error),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_connect_generate_keypair(
    out_pk: *mut c_uchar,
    out_sk: *mut c_uchar,
) -> c_int {
    unsafe {
        if out_pk.is_null() || out_sk.is_null() {
            return -1;
        }
        let scheme = iroha_crypto::kex::X25519Sha256::new();
        let (pk, sk) = match scheme.try_keypair(KeyGenOption::Random) {
            Ok(keypair) => keypair,
            Err(_) => return ERR_CONNECT_KEYPAIR,
        };
        ptr::copy_nonoverlapping(pk.as_bytes().as_ptr(), out_pk, 32);
        let sk_bytes = Zeroizing::new(sk.to_bytes());
        ptr::copy_nonoverlapping(sk_bytes.as_ref().as_ptr(), out_sk, 32);
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_connect_public_from_private(
    sk_ptr: *const c_uchar,
    out_pk: *mut c_uchar,
) -> c_int {
    unsafe {
        if sk_ptr.is_null() || out_pk.is_null() {
            return -1;
        }
        let sk_bytes = match read_32_bytes(sk_ptr) {
            Ok(b) => b,
            Err(code) => return code,
        };
        let scheme = iroha_crypto::kex::X25519Sha256::new();
        let sk = x25519_dalek::StaticSecret::from(sk_bytes);
        let (derived_pk, _) = scheme.keypair(KeyGenOption::FromPrivateKey(sk));
        let pk = iroha_crypto::kex::X25519Sha256::encode_public_key(&derived_pk);
        let pk_slice: &[u8] = pk.as_ref();
        debug_assert_eq!(pk_slice.len(), 32);
        ptr::copy_nonoverlapping(pk_slice.as_ptr(), out_pk, pk_slice.len());
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_connect_derive_keys(
    sk_ptr: *const c_uchar,
    peer_pk_ptr: *const c_uchar,
    sid_ptr: *const c_uchar,
    out_app_ptr: *mut c_uchar,
    out_wallet_ptr: *mut c_uchar,
) -> c_int {
    unsafe {
        if sk_ptr.is_null()
            || peer_pk_ptr.is_null()
            || sid_ptr.is_null()
            || out_app_ptr.is_null()
            || out_wallet_ptr.is_null()
        {
            return -1;
        }
        let local_sk = match read_32_bytes(sk_ptr) {
            Ok(bytes) => bytes,
            Err(code) => return code,
        };
        let peer_pk = match read_32_bytes(peer_pk_ptr) {
            Ok(bytes) => bytes,
            Err(code) => return code,
        };
        let sid = match read_32_bytes(sid_ptr) {
            Ok(bytes) => bytes,
            Err(code) => return code,
        };
        let (app_key, wallet_key) = match connect_sdk::x25519_derive_keys(&local_sk, &peer_pk, &sid)
        {
            Ok(keys) => keys,
            Err(_) => return -2,
        };
        ptr::copy_nonoverlapping(app_key.as_ptr(), out_app_ptr, 32);
        ptr::copy_nonoverlapping(wallet_key.as_ptr(), out_wallet_ptr, 32);
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_connect_encrypt_envelope(
    key_ptr: *const c_uchar,
    sid_ptr: *const c_uchar,
    dir: c_uchar,
    env_ptr: *const c_uchar,
    env_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if key_ptr.is_null()
            || sid_ptr.is_null()
            || env_ptr.is_null()
            || out_ptr.is_null()
            || out_len.is_null()
        {
            return -1;
        }
        let key = match read_32_bytes(key_ptr) {
            Ok(bytes) => bytes,
            Err(code) => return code,
        };
        let sid = match read_32_bytes(sid_ptr) {
            Ok(bytes) => bytes,
            Err(code) => return code,
        };
        let direction = match dir {
            0 => proto::Dir::AppToWallet,
            1 => proto::Dir::WalletToApp,
            _ => return -2,
        };
        let env_bytes = std::slice::from_raw_parts(env_ptr, env_len as usize);
        let envelope = match decode_envelope(env_bytes) {
            Ok(env) => env,
            Err(_) => return -3,
        };
        let frame =
            connect_sdk::seal_envelope(&key, &sid, direction, envelope.seq, envelope.payload);
        write_connect_frame(&frame, out_ptr, out_len, ERR_ALLOC)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_connect_decrypt_ciphertext(
    key_ptr: *const c_uchar,
    frame_ptr: *const c_uchar,
    frame_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if key_ptr.is_null() || frame_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let key = match read_32_bytes(key_ptr) {
            Ok(bytes) => bytes,
            Err(code) => return code,
        };
        let frame_bytes = std::slice::from_raw_parts(frame_ptr, frame_len as usize);
        let frame = match decode_connect_frame(frame_bytes) {
            Ok(f) => f,
            Err(_) => return -2,
        };
        let envelope = match connect_sdk::open_envelope(&key, &frame) {
            Ok(env) => env,
            Err(_) => return -3,
        };
        let buf = match encode_envelope_framed(&envelope) {
            Ok(buf) => buf,
            Err(_) => return ERR_CONNECT_ENCODE,
        };
        if let Err(code) = write_bytes(out_ptr, out_len, &buf) {
            return code;
        }
        0
    }
}

// ---------------- Control frame decode helpers ----------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_kind(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_sid_ptr: *mut c_uchar, // 32 bytes
    out_dir: *mut c_uchar,     // 0/1
    out_seq: *mut u64,
    out_kind: *mut u16,
) -> c_int {
    unsafe {
        if inp_ptr.is_null()
            || out_sid_ptr.is_null()
            || out_dir.is_null()
            || out_seq.is_null()
            || out_kind.is_null()
        {
            return -1;
        }
        let frame = match decode_connect_frame_input(inp_ptr, inp_len) {
            Ok(frame) => frame,
            Err(code) => return code,
        };
        let kind: u16 = match frame.kind {
            proto::FrameKind::Control(proto::ConnectControlV1::Open { .. }) => 1,
            proto::FrameKind::Control(proto::ConnectControlV1::Approve { .. }) => 2,
            proto::FrameKind::Control(proto::ConnectControlV1::Reject { .. }) => 3,
            proto::FrameKind::Control(proto::ConnectControlV1::Close { .. }) => 4,
            proto::FrameKind::Control(proto::ConnectControlV1::Ping { .. }) => 5,
            proto::FrameKind::Control(proto::ConnectControlV1::Pong { .. }) => 6,
            proto::FrameKind::Control(proto::ConnectControlV1::ServerEvent { .. }) => 7,
            proto::FrameKind::Ciphertext(_) => 100,
        };
        ptr::copy_nonoverlapping(frame.sid.as_ptr(), out_sid_ptr, 32);
        *out_dir = match frame.dir {
            proto::Dir::AppToWallet => 0,
            proto::Dir::WalletToApp => 1,
        };
        *out_seq = frame.seq;
        *out_kind = kind;
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_open_pub(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_pk: *mut c_uchar,
) -> c_int {
    unsafe {
        if out_pk.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        match control {
            proto::ConnectControlV1::Open { app_pk, .. } => {
                ptr::copy_nonoverlapping(app_pk.as_ptr(), out_pk, 32);
                0
            }
            _ => -3,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_approve_pub(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_pk: *mut c_uchar,
) -> c_int {
    unsafe {
        if out_pk.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        match control {
            proto::ConnectControlV1::Approve { wallet_pk, .. } => {
                ptr::copy_nonoverlapping(wallet_pk.as_ptr(), out_pk, 32);
                0
            }
            _ => -3,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_approve_account(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -4) {
            Ok(control) => control,
            Err(code) => return code,
        };
        match control {
            proto::ConnectControlV1::Approve { account_id, .. } => {
                match write_bytes(out_ptr, out_len, account_id.as_bytes()) {
                    Ok(()) => 0,
                    Err(_) => -3,
                }
            }
            _ => -4,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_approve_sig(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_sig: *mut c_uchar,
) -> c_int {
    unsafe {
        if out_sig.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -4) {
            Ok(control) => control,
            Err(code) => return code,
        };
        match control {
            proto::ConnectControlV1::Approve { sig_wallet, .. } => match sig_wallet.algorithm {
                Algorithm::Ed25519 => {
                    let bytes = sig_wallet.bytes();
                    if bytes.len() != 64 {
                        return -3;
                    }
                    ptr::copy_nonoverlapping(bytes.as_ptr(), out_sig, 64);
                    0
                }
                _ => -5,
            },
            _ => -4,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_open_chain_id(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let chain_id = match control {
            proto::ConnectControlV1::Open { constraints, .. } => constraints.chain_id,
            _ => return -3,
        };
        if let Err(code) = write_bytes(out_ptr, out_len, chain_id.as_bytes()) {
            return code;
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_approve_sig_alg(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_alg_ptr: *mut *mut c_char,
    out_alg_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if out_alg_ptr.is_null() || out_alg_len.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let alg_str = match control {
            proto::ConnectControlV1::Approve { sig_wallet, .. } => {
                sig_wallet.algorithm.as_static_str()
            }
            _ => return -3,
        };
        match write_bytes(
            out_alg_ptr.cast::<*mut c_uchar>(),
            out_alg_len,
            alg_str.as_bytes(),
        ) {
            Ok(()) => 0,
            Err(_) => -4,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_close(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_role: *mut c_uchar,
    out_code: *mut u16,
    out_retryable: *mut c_uchar,
    out_reason_ptr: *mut *mut c_uchar,
    out_reason_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null()
            || out_role.is_null()
            || out_code.is_null()
            || out_retryable.is_null()
            || out_reason_ptr.is_null()
            || out_reason_len.is_null()
        {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let (who, code, reason, retryable) = match control {
            proto::ConnectControlV1::Close {
                who,
                code,
                reason,
                retryable,
            } => (who, code, reason, retryable),
            _ => return -3,
        };
        *out_role = match who {
            proto::Role::App => 0,
            proto::Role::Wallet => 1,
        };
        *out_code = code;
        *out_retryable = if retryable { 1 } else { 0 };
        if let Err(code) = write_bytes(out_reason_ptr, out_reason_len, reason.as_bytes()) {
            return code;
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_reject(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_code: *mut u16,
    out_code_id_ptr: *mut *mut c_uchar,
    out_code_id_len: *mut c_ulong,
    out_reason_ptr: *mut *mut c_uchar,
    out_reason_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null()
            || out_code.is_null()
            || out_code_id_ptr.is_null()
            || out_code_id_len.is_null()
            || out_reason_ptr.is_null()
            || out_reason_len.is_null()
        {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let (code, code_id, reason) = match control {
            proto::ConnectControlV1::Reject {
                code,
                code_id,
                reason,
            } => (code, code_id, reason),
            _ => return -3,
        };
        *out_code = code;
        if let Err(code) = write_bytes(out_code_id_ptr, out_code_id_len, code_id.as_bytes()) {
            return code;
        }
        if let Err(code) = write_bytes(out_reason_ptr, out_reason_len, reason.as_bytes()) {
            return code;
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_ping(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_nonce: *mut u64,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_nonce.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let nonce = match control {
            proto::ConnectControlV1::Ping { nonce } => nonce,
            _ => return -3,
        };
        *out_nonce = nonce;
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_pong(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_nonce: *mut u64,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_nonce.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let nonce = match control {
            proto::ConnectControlV1::Pong { nonce } => nonce,
            _ => return -3,
        };
        *out_nonce = nonce;
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_approve_account_json(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let acct = match &control {
            proto::ConnectControlV1::Approve { account_id, .. } => account_id,
            _ => return -3,
        };
        let payload = json_object([("account_id", ::norito::json!(acct.clone()))]);
        write_json_value_bridge(&payload, out_ptr, out_len, -4, -5)
    }
}

// ---------------- Permissions/Proof JSON helpers ----------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_open_app_metadata_json(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let app_meta = match &control {
            proto::ConnectControlV1::Open { app_meta, .. } => app_meta,
            _ => return -3,
        };
        let val = if let Some(meta) = app_meta {
            let url = meta
                .url
                .as_ref()
                .map(|value| JsonValue::from(value.as_str()))
                .unwrap_or(JsonValue::Null);
            let icon_hash = meta
                .icon_hash
                .as_ref()
                .map(|value| JsonValue::from(value.as_str()))
                .unwrap_or(JsonValue::Null);
            json_object([
                ("name", JsonValue::from(meta.name.as_str())),
                ("url", url),
                ("icon_hash", icon_hash),
            ])
        } else {
            json_object([])
        };
        write_json_value_bridge(&val, out_ptr, out_len, -4, -5)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_open_permissions_json(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let perms = match &control {
            proto::ConnectControlV1::Open { permissions, .. } => permissions,
            _ => return -3,
        };
        let val = connect_permissions_json(perms.as_ref());
        write_json_value_bridge(&val, out_ptr, out_len, -4, -5)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_approve_permissions_json(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let perms = match &control {
            proto::ConnectControlV1::Approve { permissions, .. } => permissions,
            _ => return -3,
        };
        let val = connect_permissions_json(perms.as_ref());
        write_json_value_bridge(&val, out_ptr, out_len, -4, -5)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_control_approve_proof_json(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let control = match decode_control_input((inp_ptr, inp_len), -3) {
            Ok(control) => control,
            Err(code) => return code,
        };
        let proof = match &control {
            proto::ConnectControlV1::Approve { proof, .. } => proof,
            _ => return -3,
        };
        let val = if let Some(p) = proof {
            json_object([
                ("domain", ::norito::json!(p.domain.clone())),
                ("uri", ::norito::json!(p.uri.clone())),
                ("statement", ::norito::json!(p.statement.clone())),
                ("issued_at", ::norito::json!(p.issued_at.clone())),
                ("nonce", ::norito::json!(p.nonce.clone())),
            ])
        } else {
            json_object([])
        };
        write_json_value_bridge(&val, out_ptr, out_len, -4, -5)
    }
}

// ---------------- Extended control encoders ----------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_control_open_ext(
    sid_ptr: *const c_uchar,
    dir: c_uchar,
    seq: u64,
    app_pk_ptr: *const c_uchar,
    app_pk_len: c_ulong,
    app_meta_ptr: *const c_uchar,
    app_meta_len: c_ulong,
    chain_id_ptr: *const c_char,
    perms_ptr: *const c_uchar,
    perms_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sid_ptr.is_null()
            || app_pk_ptr.is_null()
            || chain_id_ptr.is_null()
            || out_ptr.is_null()
            || out_len.is_null()
        {
            return -1;
        }
        if app_pk_len != 32 {
            return -2;
        }
        let Ok(app_pk) = read_32_bytes(app_pk_ptr) else {
            return -1;
        };
        let chain_cstr = std::ffi::CStr::from_ptr(chain_id_ptr);
        let chain_id = chain_cstr.to_string_lossy().to_string();
        let app_meta = match parse_app_meta_bytes(app_meta_ptr, app_meta_len) {
            Ok(meta) => meta,
            Err(code) => return code,
        };
        let permissions = if !perms_ptr.is_null() && perms_len > 0 {
            let j = std::slice::from_raw_parts(perms_ptr, perms_len as usize);
            if let Ok(val) = norito::json::from_slice::<norito::json::Value>(j) {
                let methods = val
                    .get("methods")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_else(Vec::new);
                let events = val
                    .get("events")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_else(Vec::new);
                let resources = val.get("resources").and_then(|v| v.as_array()).map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                });
                Some(proto::PermissionsV1 {
                    methods,
                    events,
                    resources,
                })
            } else {
                None
            }
        } else {
            None
        };
        let ctrl = proto::ConnectControlV1::Open {
            app_pk,
            app_meta,
            constraints: proto::Constraints { chain_id },
            permissions,
        };
        write_control_frame((sid_ptr, dir, -3), seq, ctrl, (out_ptr, out_len), -5)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_control_approve_ext(
    sid_ptr: *const c_uchar,
    dir: c_uchar,
    seq: u64,
    wallet_pk_ptr: *const c_uchar,
    wallet_pk_len: c_ulong,
    account_cstr: *const c_char,
    perms_ptr: *const c_uchar,
    perms_len: c_ulong,
    proof_ptr: *const c_uchar,
    proof_len: c_ulong,
    sig_ptr: *const c_uchar,
    sig_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sid_ptr.is_null()
            || wallet_pk_ptr.is_null()
            || account_cstr.is_null()
            || sig_ptr.is_null()
            || out_ptr.is_null()
            || out_len.is_null()
        {
            return -1;
        }
        if wallet_pk_len != 32 {
            return -2;
        }
        let Ok(wallet_pk) = read_32_bytes(wallet_pk_ptr) else {
            return -1;
        };
        let account_id = std::ffi::CStr::from_ptr(account_cstr)
            .to_string_lossy()
            .to_string();
        let permissions = match parse_permissions_bytes(perms_ptr, perms_len) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let proof = match parse_proof_bytes(proof_ptr, proof_len) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let sig_bytes = std::slice::from_raw_parts(sig_ptr, sig_len as usize);
        let sig_wallet = match proto::WalletSignatureV1::from_ed25519_bytes(sig_bytes) {
            Some(sig) => sig,
            None => return -4,
        };
        let ctrl = proto::ConnectControlV1::Approve {
            wallet_pk,
            account_id,
            permissions,
            proof,
            sig_wallet,
        };
        write_control_frame((sid_ptr, dir, -3), seq, ctrl, (out_ptr, out_len), -5)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_control_approve_ext_with_alg(
    sid_ptr: *const c_uchar,
    dir: c_uchar,
    seq: u64,
    wallet_pk_ptr: *const c_uchar,
    account_ptr: *const c_char,
    account_len: c_ulong,
    permissions_json_ptr: *const c_char,
    permissions_json_len: c_ulong,
    proof_json_ptr: *const c_char,
    proof_json_len: c_ulong,
    alg_ptr: *const c_char,
    alg_len: c_ulong,
    sig_ptr: *const c_uchar,
    sig_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sid_ptr.is_null()
            || wallet_pk_ptr.is_null()
            || account_ptr.is_null()
            || sig_ptr.is_null()
            || out_ptr.is_null()
            || out_len.is_null()
        {
            return -1;
        }
        let Ok(wallet_pk_arr) = read_32_bytes(wallet_pk_ptr) else {
            return -1;
        };

        let account_id = match std::str::from_utf8(std::slice::from_raw_parts(
            account_ptr as *const u8,
            account_len as usize,
        )) {
            Ok(s) => s.to_string(),
            Err(_) => return -3,
        };
        let permissions = match parse_permissions_bytes(
            permissions_json_ptr as *const u8,
            permissions_json_len,
        ) {
            Ok(p) => p,
            Err(code) => return code,
        };

        let proof = match parse_proof_bytes(proof_json_ptr as *const u8, proof_json_len) {
            Ok(p) => p,
            Err(code) => return code,
        };

        let algorithm = match parse_algorithm_cstr(alg_ptr, alg_len) {
            Ok(a) => a,
            Err(code) => return code,
        };
        let sig_bytes = std::slice::from_raw_parts(sig_ptr, sig_len as usize);
        let sig_wallet = match connect_wallet_signature_from_algorithm_bytes(algorithm, sig_bytes) {
            Some(signature) => signature,
            None => return -4,
        };
        let ctrl = proto::ConnectControlV1::Approve {
            wallet_pk: wallet_pk_arr,
            account_id,
            permissions,
            proof,
            sig_wallet,
        };
        write_control_frame((sid_ptr, dir, -2), seq, ctrl, (out_ptr, out_len), -5)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_control_reject(
    sid_ptr: *const c_uchar,
    dir: c_uchar,
    seq: u64,
    code: u16,
    code_id_ptr: *const c_char,
    code_id_len: c_ulong,
    reason_ptr: *const c_char,
    reason_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sid_ptr.is_null() || code_id_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let code_id_bytes =
            std::slice::from_raw_parts(code_id_ptr as *const u8, code_id_len as usize);
        let code_id = match std::str::from_utf8(code_id_bytes) {
            Ok(s) => s.to_string(),
            Err(_) => return -3,
        };
        let reason = if !reason_ptr.is_null() && reason_len > 0 {
            let bytes = std::slice::from_raw_parts(reason_ptr as *const u8, reason_len as usize);
            match std::str::from_utf8(bytes) {
                Ok(s) => s.to_string(),
                Err(_) => return -4,
            }
        } else {
            String::new()
        };
        let ctrl = proto::ConnectControlV1::Reject {
            code,
            code_id,
            reason,
        };
        write_control_frame((sid_ptr, dir, -2), seq, ctrl, (out_ptr, out_len), -5)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_control_close(
    sid_ptr: *const c_uchar,
    dir: c_uchar,
    seq: u64,
    who_raw: c_uchar,
    code: u16,
    reason_ptr: *const c_char,
    reason_len: c_ulong,
    retryable: c_uchar,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sid_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let who = match who_raw {
            0 => proto::Role::App,
            1 => proto::Role::Wallet,
            _ => return -3,
        };
        let reason = if !reason_ptr.is_null() && reason_len > 0 {
            let bytes = std::slice::from_raw_parts(reason_ptr as *const u8, reason_len as usize);
            match std::str::from_utf8(bytes) {
                Ok(s) => s.to_string(),
                Err(_) => return -4,
            }
        } else {
            String::new()
        };
        let ctrl = proto::ConnectControlV1::Close {
            who,
            code,
            reason,
            retryable: retryable != 0,
        };
        write_control_frame((sid_ptr, dir, -2), seq, ctrl, (out_ptr, out_len), -5)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_control_ping(
    sid_ptr: *const c_uchar,
    dir: c_uchar,
    seq: u64,
    nonce: u64,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sid_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let ctrl = proto::ConnectControlV1::Ping { nonce };
        write_control_frame((sid_ptr, dir, -2), seq, ctrl, (out_ptr, out_len), -3)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_control_pong(
    sid_ptr: *const c_uchar,
    dir: c_uchar,
    seq: u64,
    nonce: u64,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sid_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let ctrl = proto::ConnectControlV1::Pong { nonce };
        write_control_frame((sid_ptr, dir, -2), seq, ctrl, (out_ptr, out_len), -3)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_ciphertext_frame(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_sid_ptr: *mut c_uchar, // must point to 32 bytes
    out_dir: *mut c_uchar,     // 0 or 1
    out_seq: *mut u64,
    out_aead_ptr: *mut *mut c_uchar,
    out_aead_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null()
            || out_sid_ptr.is_null()
            || out_dir.is_null()
            || out_seq.is_null()
            || out_aead_ptr.is_null()
            || out_aead_len.is_null()
        {
            return -1;
        }
        let frame = match decode_connect_frame_input(inp_ptr, inp_len) {
            Ok(frame) => frame,
            Err(code) => return code,
        };
        let (dir, seq, ct) = match frame.kind {
            proto::FrameKind::Ciphertext(ct) => (frame.dir, frame.seq, ct),
            _ => return -3,
        };
        ptr::copy_nonoverlapping(frame.sid.as_ptr(), out_sid_ptr, 32);
        *out_dir = match dir {
            proto::Dir::AppToWallet => 0,
            proto::Dir::WalletToApp => 1,
        };
        *out_seq = seq;
        let len = ct.aead.len();
        let mem = malloc(len);
        if mem.is_null() {
            return -4;
        }
        ptr::copy_nonoverlapping(ct.aead.as_ptr(), mem as *mut u8, len);
        *out_aead_ptr = mem as *mut u8;
        *out_aead_len = len as c_ulong;
        0
    }
}

struct KagemushaRecursiveSpendArtifactIngestV4 {
    manifest: KagemushaRecursiveSpendArtifactManifestV4,
    manifest_sha256: [u8; 32],
    state: KagemushaArtifactIngestStateV4,
    /// POSIX-only O_RDONLY descriptor pinned to the same anonymous inode while
    /// `file` remains the private writable streaming descriptor.
    retained_read_only: Option<File>,
    /// Non-POSIX fallback retained only until the writable descriptor can be
    /// closed and the create-new path reopened read-only.
    staging_path: Option<tempfile::TempPath>,
    sealed_read_only: bool,
}

struct KagemushaArtifactIngestStateV4 {
    descriptor: offline::KagemushaPastaCycleArtifactV4,
    file: Option<File>,
    framed_sha256: Sha256,
    written: u64,
    ready: bool,
    failed: bool,
}

impl std::ops::Deref for KagemushaRecursiveSpendArtifactIngestV4 {
    type Target = KagemushaArtifactIngestStateV4;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl std::ops::DerefMut for KagemushaRecursiveSpendArtifactIngestV4 {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}

/// One immutable, read-only installed artifact in canonical manifest order.
struct KagemushaRecursiveSpendInstalledArtifactV4 {
    parity: KagemushaPastaCycleParityV1,
    descriptor: offline::KagemushaPastaCycleArtifactV4,
    file: Arc<Mutex<File>>,
}

fn lock_kagemusha_recursive_spend_source_mutex_v4<T>(
    mutex: &Mutex<T>,
) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        // These mutexes serialize access to immutable, read-only artifacts.
        // Every use rewinds and core reauthenticates the complete frame, so a
        // worker panic must not permanently disable later offline cash.
        Err(poisoned) => {
            mutex.clear_poison();
            poisoned.into_inner()
        }
    }
}

#[doc = "Pinned source for one authenticated production release.\n\nThe bridge only selects and lends a complete framed file. Core remains the\nsole owner of KRV4 release binding, role checks, both digest passes, exact\npayload consumption, and trailing-byte rejection."]
struct KagemushaRecursiveSpendInstalledArtifactSourceV4 {
    authenticated_release: KagemushaAuthenticatedReleaseV4,
    manifest_sha256: [u8; 32],
    artifacts: Vec<KagemushaRecursiveSpendInstalledArtifactV4>,
    access_permit: Mutex<()>,
}

impl KagemushaRecursiveSpendInstalledArtifactSourceV4 {
    fn new(
        authenticated_release: KagemushaAuthenticatedReleaseV4,
        artifacts: Vec<KagemushaRecursiveSpendInstalledArtifactV4>,
    ) -> BridgeResult<Self> {
        let manifest_sha256 = authenticated_release.manifest_sha256();
        let expected = authenticated_release
            .manifest()
            .profiles
            .iter()
            .flat_map(|profile| {
                profile
                    .artifacts
                    .iter()
                    .map(move |descriptor| (profile.parity, descriptor))
            })
            .collect::<Vec<_>>();
        if manifest_sha256 == [0; 32]
            || expected.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
            || artifacts.len() != expected.len()
            || artifacts
                .iter()
                .zip(expected)
                .any(|(artifact, (parity, descriptor))| {
                    artifact.parity != parity || artifact.descriptor != *descriptor
                })
        {
            return Err(KagemushaArtifactError);
        }
        Ok(Self {
            authenticated_release,
            manifest_sha256,
            artifacts,
            access_permit: Mutex::new(()),
        })
    }

    fn artifact(
        &self,
        parity: KagemushaPastaCycleParityV1,
        kind: KagemushaPastaCycleArtifactKindV4,
    ) -> Result<&KagemushaRecursiveSpendInstalledArtifactV4, String> {
        let descriptor = kagemusha_artifact_v4::kagemusha_artifact_descriptor_v4(
            self.authenticated_release.manifest(),
            parity,
            kind,
        )?;
        self.artifacts
            .iter()
            .find(|artifact| {
                artifact.parity == parity
                    && artifact.descriptor.kind == kind
                    && artifact.descriptor == *descriptor
            })
            .ok_or_else(|| "installed Kagemusha V4 artifact role is absent".to_owned())
    }

    fn with_selected_file<T>(
        &self,
        parity: KagemushaPastaCycleParityV1,
        kind: KagemushaPastaCycleArtifactKindV4,
        consume: impl FnOnce(&mut File) -> Result<T, String>,
    ) -> Result<T, String> {
        let _access = lock_kagemusha_recursive_spend_source_mutex_v4(&self.access_permit);
        let artifact = self.artifact(parity, kind)?;
        let mut file = lock_kagemusha_recursive_spend_source_mutex_v4(&artifact.file);
        file.seek(SeekFrom::Start(0)).map_err(|error| {
            format!("failed to rewind installed Kagemusha V4 artifact: {error}")
        })?;
        let outcome = consume(&mut file);
        let rewind = file.seek(SeekFrom::Start(0)).map(|_| ()).map_err(|error| {
            format!("failed to restore installed Kagemusha V4 artifact cursor: {error}")
        });
        match (outcome, rewind) {
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error),
            (Ok(value), Ok(())) => Ok(value),
        }
    }

    fn validate_snapshot(&self) -> BridgeResult<()> {
        let expected = self
            .authenticated_release
            .manifest()
            .profiles
            .iter()
            .flat_map(|profile| {
                profile
                    .artifacts
                    .iter()
                    .map(move |descriptor| (profile.parity, descriptor))
            });
        if self.manifest_sha256 != self.authenticated_release.manifest_sha256()
            || self.artifacts.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        {
            return Err(KagemushaArtifactError);
        }
        for (artifact, (parity, descriptor)) in self.artifacts.iter().zip(expected) {
            let file = lock_kagemusha_recursive_spend_source_mutex_v4(&artifact.file);
            if artifact.parity != parity
                || artifact.descriptor != *descriptor
                || require_sealed_kagemusha_recursive_spend_artifact_v4(
                    &file,
                    descriptor.size_bytes,
                )
                .is_err()
            {
                return Err(KagemushaArtifactError);
            }
        }
        Ok(())
    }
}

impl kagemusha_artifact_source_v4::KagemushaAuthenticatedArtifactSourceV4
    for KagemushaRecursiveSpendInstalledArtifactSourceV4
{
    fn authenticated_release(&self) -> &KagemushaAuthenticatedReleaseV4 {
        &self.authenticated_release
    }

    fn with_framed_artifact(
        &self,
        parity: KagemushaPastaCycleParityV1,
        kind: KagemushaPastaCycleArtifactKindV4,
        consume: &mut dyn FnMut(
            &mut dyn kagemusha_artifact_source_v4::KagemushaArtifactReadSeekV4,
        ) -> Result<(), String>,
    ) -> Result<(), String> {
        self.with_selected_file(parity, kind, |file| consume(file))
    }
}

/// One separately authenticated ABI-21 release retained in canonical
/// Eq/role then Ep/role manifest order.
struct KagemushaRecursiveSpendInstalledArtifactSetV4 {
    promotion_record: KagemushaRecursiveSpendPromotedReleaseV4,
    manifest_sha256: [u8; 32],
    source: Arc<KagemushaRecursiveSpendInstalledArtifactSourceV4>,
    qualified_source: Arc<kagemusha_artifact_source_v4::KagemushaQualifiedArtifactSourceV4>,
}

impl KagemushaRecursiveSpendInstalledArtifactSetV4 {
    fn manifest(&self) -> &KagemushaRecursiveSpendArtifactManifestV4 {
        self.qualified_source.authenticated_release().manifest()
    }

    fn validate_live_inventory(&self) -> BridgeResult<()> {
        self.promotion_record
            .validate_against_authenticated_release(self.qualified_source.authenticated_release())
            .map_err(|_| KagemushaArtifactError)?;
        self.manifest()
            .validate()
            .map_err(|_| KagemushaArtifactError)?;
        let manifest_bytes =
            norito::to_bytes(self.manifest()).map_err(|_| KagemushaArtifactError)?;
        if self.manifest_sha256 == [0; 32]
            || self
                .qualified_source
                .authenticated_release()
                .manifest_sha256()
                != self.manifest_sha256
            || self
                .qualified_source
                .authenticated_release()
                .release_attestation_sha256()
                == [0; 32]
            || self
                .qualified_source
                .authenticated_release()
                .release_policy_sha256()
                == [0; 32]
            || <[u8; 32]>::from(Sha256::digest(&manifest_bytes)) != self.manifest_sha256
        {
            return Err(KagemushaArtifactError);
        }
        self.source.validate_snapshot()
    }
}

#[doc = "Mode-safe view consumed by the one real ABI-21 prover/verifier lifecycle.\nProduction and the explicitly feature-gated candidate lab provide separate\nregistries and authentication rules, but converge only after their artifact\npayloads have been semantically validated by the core KRV4 parser."]
trait KagemushaRecursiveSpendArtifactSetViewV4 {
    fn manifest(&self) -> &KagemushaRecursiveSpendArtifactManifestV4;
    fn manifest_sha256(&self) -> [u8; 32];
    fn validate_live_inventory(&self) -> BridgeResult<()>;
    fn runtime_verifier(&self) -> BridgeResult<kagemusha_v2::KagemushaPastaCycleOpaqueVerifierV4>;
    fn runtime_prover(&self) -> BridgeResult<kagemusha_v2::KagemushaPastaCycleOpaqueProverV4>;
    fn verify_topup_roster_binding(
        &self,
        roster: &KagemushaTopUpFinalityRosterArtifactV2,
    ) -> BridgeResult<()>;
    fn verify_topup_finality(
        &self,
        proof: &KagemushaTopUpFinalityProofV2,
        roster: &KagemushaTopUpFinalityRosterArtifactV2,
        anchor: &KagemushaRecursiveSpendTopUpAnchorV4,
    ) -> BridgeResult<()>;
    fn validate_proof_envelope(
        &self,
        envelope: &offline::KagemushaPastaCycleProofEnvelopeV4,
    ) -> BridgeResult<()>;
}

impl KagemushaRecursiveSpendArtifactSetViewV4 for KagemushaRecursiveSpendInstalledArtifactSetV4 {
    fn manifest(&self) -> &KagemushaRecursiveSpendArtifactManifestV4 {
        self.manifest()
    }

    fn manifest_sha256(&self) -> [u8; 32] {
        self.manifest_sha256
    }

    fn validate_live_inventory(&self) -> BridgeResult<()> {
        self.validate_live_inventory()
    }

    fn runtime_verifier(&self) -> BridgeResult<kagemusha_v2::KagemushaPastaCycleOpaqueVerifierV4> {
        self.validate_live_inventory()?;
        kagemusha_v2::KagemushaPastaCycleOpaqueVerifierV4::from_qualified_artifact_source(
            Arc::clone(&self.qualified_source),
        )
        .map_err(|_| KagemushaArtifactError)
    }

    fn runtime_prover(&self) -> BridgeResult<kagemusha_v2::KagemushaPastaCycleOpaqueProverV4> {
        self.validate_live_inventory()?;
        kagemusha_v2::KagemushaPastaCycleOpaqueProverV4::from_qualified_artifact_source(Arc::clone(
            &self.qualified_source,
        ))
        .map_err(|_| KagemushaArtifactError)
    }

    fn verify_topup_roster_binding(
        &self,
        roster: &KagemushaTopUpFinalityRosterArtifactV2,
    ) -> BridgeResult<()> {
        verify_kagemusha_topup_roster_binding_v4(roster, self.manifest())
    }

    fn verify_topup_finality(
        &self,
        proof: &KagemushaTopUpFinalityProofV2,
        roster: &KagemushaTopUpFinalityRosterArtifactV2,
        anchor: &KagemushaRecursiveSpendTopUpAnchorV4,
    ) -> BridgeResult<()> {
        kagemusha_finality::verify_kagemusha_topup_finality_v4(
            proof,
            roster,
            anchor,
            self.manifest(),
            self.manifest_sha256,
        )
        .map(|_| ())
        .map_err(|_| KagemushaProofError)
    }

    fn validate_proof_envelope(
        &self,
        envelope: &offline::KagemushaPastaCycleProofEnvelopeV4,
    ) -> BridgeResult<()> {
        envelope
            .validate_against_manifest(self.manifest())
            .map_err(|_| KagemushaArtifactError)
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
pub const KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_DO_NOT_SHIP_MARKER_V2: &str =
    "KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_DO_NOT_SHIP_V2";

/// Link-visible marker required by the non-shipping Android lab packager.
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[used]
#[unsafe(no_mangle)]
pub static CONNECT_NORITO_KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_DO_NOT_SHIP_V2: [u8;
    KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_DO_NOT_SHIP_MARKER_V2.len()] =
    *b"KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_DO_NOT_SHIP_V2";

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaCandidateEvidenceLabArtifactIdentityV2 {
    role: String,
    framed_size_bytes: u64,
    framed_sha256: [u8; 32],
    payload_size_bytes: u64,
    payload_sha256: [u8; 32],
}

/// Canonical Rust-observed identity exported into signed physical-device
/// evidence. This is evidence about a candidate run, never a promotion record.
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaCandidateEvidenceLabAcceptedIdentityV2 {
    schema: String,
    version: u16,
    candidate_record_sha256: [u8; 32],
    candidate_manifest_sha256: [u8; 32],
    native_accepted_inventory_sha256: [u8; 32],
    production_capability_observed: bool,
    generation: String,
    source_commit: String,
    source_tree_sha256: [u8; 32],
    source_repo_dirty: bool,
    bridge_abi_version: u32,
    artifacts: Vec<KagemushaCandidateEvidenceLabArtifactIdentityV2>,
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
struct KagemushaCandidateEvidenceLabArtifactIngestV4 {
    candidate: offline::KagemushaRecursiveSpendCandidateV4,
    candidate_sha256: [u8; 32],
    manifest_sha256: [u8; 32],
    state: KagemushaArtifactIngestStateV4,
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
struct KagemushaCandidateEvidenceLabInstalledArtifactSetV4 {
    candidate: offline::KagemushaRecursiveSpendCandidateV4,
    candidate_sha256: [u8; 32],
    manifest_sha256: [u8; 32],
    artifacts: Vec<Arc<Mutex<KagemushaCandidateEvidenceLabArtifactIngestV4>>>,
    accepted_identity: KagemushaCandidateEvidenceLabAcceptedIdentityV2,
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
impl KagemushaCandidateEvidenceLabInstalledArtifactSetV4 {
    fn manifest(&self) -> &KagemushaRecursiveSpendArtifactManifestV4 {
        &self.candidate.manifest
    }

    fn validate_live_inventory(&self) -> BridgeResult<()> {
        self.candidate
            .validate()
            .map_err(|_| KagemushaArtifactError)?;
        let candidate_sha256 = self
            .candidate
            .sha256()
            .map_err(|_| KagemushaArtifactError)?;
        let manifest_bytes =
            norito::to_bytes(self.manifest()).map_err(|_| KagemushaArtifactError)?;
        if self.candidate_sha256 == [0; 32]
            || self.manifest_sha256 == [0; 32]
            || candidate_sha256 != self.candidate_sha256
            || <[u8; 32]>::from(Sha256::digest(manifest_bytes)) != self.manifest_sha256
            || self.accepted_identity.candidate_record_sha256 != self.candidate_sha256
            || self.accepted_identity.candidate_manifest_sha256 != self.manifest_sha256
            || self.accepted_identity.production_capability_observed
            || !self.accepted_identity.source_repo_dirty
            || offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE
        {
            return Err(KagemushaArtifactError);
        }
        let descriptors = self
            .manifest()
            .profiles
            .iter()
            .flat_map(|profile| profile.artifacts.iter())
            .collect::<Vec<_>>();
        if descriptors.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
            || self.artifacts.len() != descriptors.len()
            || self.accepted_identity.artifacts.len() != descriptors.len()
        {
            return Err(KagemushaArtifactError);
        }
        for ((artifact, descriptor), identity) in self
            .artifacts
            .iter()
            .zip(descriptors)
            .zip(&self.accepted_identity.artifacts)
        {
            let artifact = artifact.lock().map_err(|_| KagemushaArtifactError)?;
            let file = artifact.state.file.as_ref().ok_or(KagemushaArtifactError)?;
            if !artifact.state.ready
                || artifact.state.failed
                || artifact.candidate != self.candidate
                || artifact.candidate_sha256 != self.candidate_sha256
                || artifact.manifest_sha256 != self.manifest_sha256
                || &artifact.state.descriptor != descriptor
                || identity.framed_size_bytes != descriptor.size_bytes
                || identity.framed_sha256 != descriptor.sha256
                || identity.payload_size_bytes != descriptor.payload_size_bytes
                || identity.payload_sha256 != descriptor.payload_sha256
                || file.metadata().map_err(|_| KagemushaArtifactError)?.len()
                    != descriptor.size_bytes
            {
                return Err(KagemushaArtifactError);
            }
        }
        Ok(())
    }

    fn candidate_payload(
        &self,
        parity: KagemushaPastaCycleParityV1,
        kind: KagemushaPastaCycleArtifactKindV4,
    ) -> BridgeResult<kagemusha_artifact_v4::KagemushaValidatedArtifactPayloadV4> {
        self.validate_live_inventory()?;
        let descriptor = self
            .manifest()
            .profiles
            .iter()
            .find(|profile| profile.parity == parity)
            .and_then(|profile| {
                profile
                    .artifacts
                    .iter()
                    .find(|descriptor| descriptor.kind == kind)
            })
            .ok_or(KagemushaArtifactError)?;
        let artifact = self
            .artifacts
            .iter()
            .find(|artifact| {
                artifact
                    .lock()
                    .is_ok_and(|artifact| artifact.state.descriptor == *descriptor)
            })
            .ok_or(KagemushaArtifactError)?;
        let mut artifact = artifact.lock().map_err(|_| KagemushaArtifactError)?;
        let file = artifact.state.file.as_mut().ok_or(KagemushaArtifactError)?;
        file.seek(SeekFrom::Start(0))
            .map_err(|_| KagemushaArtifactError)?;
        kagemusha_artifact_v4::read_kagemusha_pasta_cycle_candidate_artifact_v4(
            file,
            &self.candidate,
            self.candidate_sha256,
            self.manifest_sha256,
            descriptor,
        )
        .map_err(|_| KagemushaArtifactError)
    }

    fn candidate_proving_key_spool(
        &self,
        parity: KagemushaPastaCycleParityV1,
    ) -> BridgeResult<File> {
        use KagemushaPastaCycleArtifactKindV4;

        self.validate_live_inventory()?;
        let descriptor = self
            .manifest()
            .profiles
            .iter()
            .find(|profile| profile.parity == parity)
            .and_then(|profile| {
                profile.artifacts.iter().find(|descriptor| {
                    descriptor.kind == KagemushaPastaCycleArtifactKindV4::ProvingKey
                })
            })
            .ok_or(KagemushaArtifactError)?;
        let artifact = self
            .artifacts
            .iter()
            .find(|artifact| {
                artifact
                    .lock()
                    .is_ok_and(|artifact| artifact.state.descriptor == *descriptor)
            })
            .ok_or(KagemushaArtifactError)?;
        let artifact = artifact.lock().map_err(|_| KagemushaArtifactError)?;
        artifact
            .state
            .file
            .as_ref()
            .ok_or(KagemushaArtifactError)?
            .try_clone()
            .map_err(|_| KagemushaArtifactError)
    }

    fn parsed_verifier(&self) -> BridgeResult<kagemusha_v2::KagemushaPastaCycleOpaqueVerifierV4> {
        self.validate_live_inventory()?;
        kagemusha_v2::KagemushaPastaCycleOpaqueVerifierV4::from_candidate_artifact_loader(
            &self.candidate,
            self.candidate_sha256,
            self.manifest_sha256,
            |parity, kind| {
                self.candidate_payload(parity, kind)
                    .map_err(|_| "failed to load candidate Kagemusha verifier role".to_owned())
            },
        )
        .map_err(|_| KagemushaArtifactError)
    }

    fn parsed_prover(&self) -> BridgeResult<kagemusha_v2::KagemushaPastaCycleOpaqueProverV4> {
        use offline::{KagemushaPastaCycleArtifactKindV4, KagemushaPastaCycleParityV1};

        self.validate_live_inventory()?;
        let step_eq_proving_key_file =
            self.candidate_proving_key_spool(KagemushaPastaCycleParityV1::StepEq)?;
        let step_ep_proving_key_file =
            self.candidate_proving_key_spool(KagemushaPastaCycleParityV1::StepEp)?;
        kagemusha_v2::KagemushaPastaCycleOpaqueProverV4::from_candidate_artifact_spool_loader(
            &self.candidate,
            self.candidate_sha256,
            self.manifest_sha256,
            step_eq_proving_key_file,
            step_ep_proving_key_file,
            |parity, kind| {
                if kind == KagemushaPastaCycleArtifactKindV4::ProvingKey {
                    return Err(
                        "bounded candidate Kagemusha role loader requested a proving key"
                            .to_owned(),
                    );
                }
                self.candidate_payload(parity, kind)
                    .map_err(|_| "failed to load candidate Kagemusha prover role".to_owned())
            },
        )
        .map_err(|_| KagemushaArtifactError)
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
impl KagemushaRecursiveSpendArtifactSetViewV4
    for KagemushaCandidateEvidenceLabInstalledArtifactSetV4
{
    fn manifest(&self) -> &KagemushaRecursiveSpendArtifactManifestV4 {
        self.manifest()
    }

    fn manifest_sha256(&self) -> [u8; 32] {
        self.manifest_sha256
    }

    fn validate_live_inventory(&self) -> BridgeResult<()> {
        self.validate_live_inventory()
    }

    fn runtime_verifier(&self) -> BridgeResult<kagemusha_v2::KagemushaPastaCycleOpaqueVerifierV4> {
        self.parsed_verifier()
    }

    fn runtime_prover(&self) -> BridgeResult<kagemusha_v2::KagemushaPastaCycleOpaqueProverV4> {
        self.parsed_prover()
    }

    fn verify_topup_roster_binding(
        &self,
        roster: &KagemushaTopUpFinalityRosterArtifactV2,
    ) -> BridgeResult<()> {
        roster
            .validate_structure()
            .map_err(|_| KagemushaProofError)?;
        self.manifest()
            .validate_unsigned_candidate()
            .map_err(|_| KagemushaProofError)?;
        let descriptor = &self.manifest().topup_finality_roster_artifact;
        descriptor.validate().map_err(|_| KagemushaProofError)?;
        let roster_bytes = norito::to_bytes(roster).map_err(|_| KagemushaProofError)?;
        if roster.chain_id != self.manifest().chain_id
            || roster.artifact_generation != self.manifest().generation
            || descriptor.artifact_generation != self.manifest().generation
            || descriptor.size_bytes
                != u64::try_from(roster_bytes.len()).map_err(|_| KagemushaProofError)?
            || descriptor.sha256 != <[u8; 32]>::from(Sha256::digest(roster_bytes))
        {
            return Err(KagemushaProofError);
        }
        Ok(())
    }

    fn verify_topup_finality(
        &self,
        proof: &KagemushaTopUpFinalityProofV2,
        roster: &KagemushaTopUpFinalityRosterArtifactV2,
        anchor: &KagemushaRecursiveSpendTopUpAnchorV4,
    ) -> BridgeResult<()> {
        kagemusha_finality::verify_kagemusha_topup_finality_candidate_evidence_lab_v4(
            proof,
            roster,
            anchor,
            self.manifest(),
            self.manifest_sha256,
        )
        .map(|_| ())
        .map_err(|_| KagemushaProofError)
    }

    fn validate_proof_envelope(
        &self,
        envelope: &offline::KagemushaPastaCycleProofEnvelopeV4,
    ) -> BridgeResult<()> {
        envelope
            .validate_against_candidate_manifest(self.manifest())
            .map_err(|_| KagemushaArtifactError)
    }
}

// Keep ABI-21 handles in a positive JNI-safe namespace and resolve them only
// through the V4 registry.
const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_NAMESPACE_V4: u64 = 0x4b34_0000_0000_0000;
const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_COUNTER_MASK_V4: u64 = 0x0000_ffff_ffff_ffff;
static KAGEMUSHA_HEAVY_PROOF_PERMIT_V4: Mutex<()> = Mutex::new(());
static KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLES_V4: AtomicU64 = AtomicU64::new(1);
static KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_REGISTRY_V4: OnceLock<
    Mutex<HashMap<u64, Arc<Mutex<KagemushaRecursiveSpendArtifactIngestV4>>>>,
> = OnceLock::new();
static KAGEMUSHA_RECURSIVE_SPEND_INSTALLED_ARTIFACT_SET_V4: OnceLock<
    Mutex<Option<Arc<KagemushaRecursiveSpendInstalledArtifactSetV4>>>,
> = OnceLock::new();
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
const KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_HANDLE_NAMESPACE_V4: u64 = 0x4c34_0000_0000_0000;
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
static KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_HANDLES_V4: AtomicU64 = AtomicU64::new(1);
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
static KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_REGISTRY_V4: OnceLock<
    Mutex<HashMap<u64, Arc<Mutex<KagemushaCandidateEvidenceLabArtifactIngestV4>>>>,
> = OnceLock::new();
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
static KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_INSTALLED_ARTIFACT_SET_V4: OnceLock<
    Mutex<Option<Arc<KagemushaCandidateEvidenceLabInstalledArtifactSetV4>>>,
> = OnceLock::new();
std::thread_local! {
    /// Set only while a JNI boundary owns the process-wide permit and is about
    /// to enter the corresponding C ABI boundary on the same thread.
    static KAGEMUSHA_HEAVY_PROOF_PREACQUIRED_V4: std::cell::Cell<bool> = const {
        std::cell::Cell::new(false)
    };
}

#[doc = "Process-wide nonblocking permit for memory-intensive Kagemusha parsing and proving.\n\nThe guard deliberately has no waiting path: an FFI caller must receive a\nretryable busy result before its potentially large request is copied or\ndecoded, rather than retaining another request while a proof is active."]
enum KagemushaHeavyProofPermitV4<'lock> {
    Acquired {
        _guard: std::sync::MutexGuard<'lock, ()>,
    },
    BorrowedFromJni,
}

fn try_acquire_kagemusha_heavy_proof_permit_from_v4(
    permit: &Mutex<()>,
) -> BridgeResult<KagemushaHeavyProofPermitV4<'_>> {
    match permit.try_lock() {
        Ok(guard) => Ok(KagemushaHeavyProofPermitV4::Acquired { _guard: guard }),
        Err(std::sync::TryLockError::WouldBlock) => Err(BridgeError::KagemushaBusy),
        Err(std::sync::TryLockError::Poisoned(error)) => {
            Ok(KagemushaHeavyProofPermitV4::Acquired {
                _guard: error.into_inner(),
            })
        }
    }
}

fn try_acquire_or_borrow_kagemusha_heavy_proof_permit_from_v4(
    permit: &Mutex<()>,
) -> BridgeResult<KagemushaHeavyProofPermitV4<'_>> {
    if KAGEMUSHA_HEAVY_PROOF_PREACQUIRED_V4.with(std::cell::Cell::get) {
        return Ok(KagemushaHeavyProofPermitV4::BorrowedFromJni);
    }
    try_acquire_kagemusha_heavy_proof_permit_from_v4(permit)
}

fn try_acquire_kagemusha_heavy_proof_permit_v4()
-> BridgeResult<KagemushaHeavyProofPermitV4<'static>> {
    try_acquire_or_borrow_kagemusha_heavy_proof_permit_from_v4(&KAGEMUSHA_HEAVY_PROOF_PERMIT_V4)
}

struct KagemushaHeavyProofPreacquiredMarkerV4;

impl Drop for KagemushaHeavyProofPreacquiredMarkerV4 {
    fn drop(&mut self) {
        KAGEMUSHA_HEAVY_PROOF_PREACQUIRED_V4.with(|preacquired| preacquired.set(false));
    }
}

enum KagemushaHeavyProofPreacquiredScopeV4<'lock> {
    Acquired {
        // Clear the thread-local borrowing marker before releasing the mutex.
        _marker: KagemushaHeavyProofPreacquiredMarkerV4,
        _permit: KagemushaHeavyProofPermitV4<'lock>,
    },
    Borrowed,
}

fn try_preacquire_kagemusha_heavy_proof_permit_from_v4(
    permit: &Mutex<()>,
) -> BridgeResult<KagemushaHeavyProofPreacquiredScopeV4<'_>> {
    if KAGEMUSHA_HEAVY_PROOF_PREACQUIRED_V4.with(std::cell::Cell::get) {
        return Ok(KagemushaHeavyProofPreacquiredScopeV4::Borrowed);
    }
    let permit = try_acquire_kagemusha_heavy_proof_permit_from_v4(permit)?;
    KAGEMUSHA_HEAVY_PROOF_PREACQUIRED_V4.with(|preacquired| preacquired.set(true));
    Ok(KagemushaHeavyProofPreacquiredScopeV4::Acquired {
        _marker: KagemushaHeavyProofPreacquiredMarkerV4,
        _permit: permit,
    })
}

fn try_preacquire_kagemusha_heavy_proof_permit_v4()
-> BridgeResult<KagemushaHeavyProofPreacquiredScopeV4<'static>> {
    try_preacquire_kagemusha_heavy_proof_permit_from_v4(&KAGEMUSHA_HEAVY_PROOF_PERMIT_V4)
}
// ABI-21 has exactly four authenticated files per parity: Params, PK, VK,
// and Bootstrap. Circuit parameters are carried inside the manifest profile.
const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4: usize = 8;
const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_SESSIONS_V4: usize =
    KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4;
const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_DECLARED_BYTES_V4: u64 =
    offline::KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_FILE_BYTES_V4
        * KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 as u64;
const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4: c_ulong = 1024 * 1024;
// Bound every language boundary, including direct C/Swift callers, before a
// release-sized slice can be materialized by the caller.
const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_CHUNK_BYTES_V4: usize = 1024 * 1024;
// Keep JNI staging to the same 1 MiB chunks used by the candidate harness so
// one Java call cannot materialize an entire release-sized artifact in Rust.
#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
const KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_JNI_MAX_CHUNK_BYTES_V4: usize =
    KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_CHUNK_BYTES_V4;
#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
const KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4: usize = 32;
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
const KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4: c_ulong =
    KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4 + 4096;
const KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_POLICY_BYTES_V1: c_ulong = 64 * 1024;
const KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_ATTESTATION_BYTES_V1: c_ulong = 1024 * 1024;
const KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1: c_ulong =
    offline::KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1 as c_ulong;
const KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_PROMOTION_BYTES_V4: c_ulong =
    offline::KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_PROMOTION_BYTES_V4 as c_ulong;
const KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4: u16 = 4;
const KAGEMUSHA_VERIFY_LOCAL_MAX_V4: usize =
    offline::KAGEMUSHA_RECURSIVE_SPEND_VERIFY_REQUEST_MAX_BYTES_V4 + 64;
const KAGEMUSHA_INIT_LOCAL_MAX_V4: usize = 8 * 1024 * 1024;
const KAGEMUSHA_TOPUP_MAX_V4: usize = offline::KAGEMUSHA_RECURSIVE_SPEND_TOPUP_REQUEST_MAX_BYTES_V4;
const KAGEMUSHA_APPEND_LOCAL_MAX_V4: usize = KAGEMUSHA_VERIFY_LOCAL_MAX_V4;
const KAGEMUSHA_REDEEM_LOCAL_MAX_V4: usize =
    offline::KAGEMUSHA_RECURSIVE_SPEND_REDEEM_REQUEST_MAX_BYTES_V4 + 64;
const KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4: usize = KAGEMUSHA_VERIFY_LOCAL_MAX_V4;
const KAGEMUSHA_AUTH_ARCHIVE_MAX_V2: usize = KAGEMUSHA_PEER_MAX_V2;
const KAGEMUSHA_REQUEST_AUTHORIZATION_PREPARATION_VERSION_V2: u16 = 2;
const KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_OBJECT_MAX_BYTES_V1: usize = 8 * 1024;
const KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_VERSION_V4: u16 = 4;
const KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_REQUEST_MAX_BYTES_V4: usize =
    KAGEMUSHA_PEER_MAX_V4 + KAGEMUSHA_AUTH_ARCHIVE_MAX_V2;
const KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_RESULT_MAX_BYTES_V4: usize = 64 * 1024;
const KAGEMUSHA_REDEMPTION_CHANGE_OPENING_DERIVATION_DOMAIN_V4: &str =
    "iroha.kagemusha.redemption-change-opening.v4";
const KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_VERSION_V4: u16 = 4;
const KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_REQUEST_MAX_BYTES_V4: usize =
    2 * KAGEMUSHA_PEER_MAX_V4 + 3 * KAGEMUSHA_AUTH_ARCHIVE_MAX_V2;
const KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_RESULT_MAX_BYTES_V4: usize = 64 * 1024;
const KAGEMUSHA_PEER_SPLIT_CHANGE_OPENING_DERIVATION_DOMAIN_V4: &str =
    "iroha.kagemusha.peer-split-change-opening.v4";
const KAGEMUSHA_PEER_SPLIT_CHANGE_SPEND_KEY_DERIVATION_CONTEXT_V4: &str =
    "iroha.kagemusha.peer-split-change-spend-key.v4";
const KAGEMUSHA_SECRET_BUFFER_HEADER_MAGIC: u64 = 0x4b41_4745_4d55_5348;

#[repr(C)]
struct KagemushaSecretBufferHeader {
    magic: u64,
    len: usize,
    len_complement: usize,
}

const KAGEMUSHA_SECRET_BUFFER_HEADER_BYTES: usize =
    core::mem::size_of::<KagemushaSecretBufferHeader>();

/// Typed hardware platform in a local unsigned authorization preparation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
enum KagemushaRequestAuthorizationPlatformV2 {
    AndroidKeyMint,
    IosAppAttest,
}

impl KagemushaRequestAuthorizationPlatformV2 {
    const fn label(self) -> &'static str {
        match self {
            Self::AndroidKeyMint => offline::OFFLINE_DEVICE_ATTESTATION_ANDROID_KEYMINT_PLATFORM,
            Self::IosAppAttest => offline::OFFLINE_DEVICE_ATTESTATION_IOS_APP_ATTEST_PLATFORM,
        }
    }

    #[cfg(any(
        target_os = "android",
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    ))]
    fn parse(label: &str) -> BridgeResult<Self> {
        match label {
            offline::OFFLINE_DEVICE_ATTESTATION_ANDROID_KEYMINT_PLATFORM => {
                Ok(Self::AndroidKeyMint)
            }
            offline::OFFLINE_DEVICE_ATTESTATION_IOS_APP_ATTEST_PLATFORM => Ok(Self::IosAppAttest),
            _ => Err(KagemushaProofError),
        }
    }
}

#[doc = "Canonical local-only unsigned preparation for a hardware authorization.\n\nIt deliberately cannot decode as `KagemushaRequestAuthorizationV2`: no signature or\nauthenticatorData is present until finalization receives the platform result."]
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaRequestAuthorizationPreparationV2 {
    version: u16,
    authority: AccountId,
    device_id: String,
    asset_definition_id: AssetDefinitionId,
    operation_id: [u8; 32],
    issued_at_ms: u64,
    expires_at_ms: u64,
    nonce: [u8; 32],
    payload_digest: [u8; 32],
    registration_hash: [u8; 32],
    platform: KagemushaRequestAuthorizationPlatformV2,
}

impl KagemushaRequestAuthorizationPreparationV2 {
    fn validate(&self) -> BridgeResult<()> {
        if self.version != KAGEMUSHA_REQUEST_AUTHORIZATION_PREPARATION_VERSION_V2
            || self.device_id.is_empty()
            || self.device_id.len() > 128
            || self.device_id.trim() != self.device_id
            || self.device_id.chars().any(char::is_control)
            || self.operation_id == [0; 32]
            || self.nonce == [0; 32]
            || self.registration_hash == [0; 32]
            || self.issued_at_ms == 0
            || self.expires_at_ms <= self.issued_at_ms
            || self.expires_at_ms - self.issued_at_ms
                > offline::KAGEMUSHA_REQUEST_AUTHORIZATION_MAX_TTL_MS_V2
        {
            return Err(KagemushaProofError);
        }
        Ok(())
    }

    fn signing_bytes(&self) -> BridgeResult<Vec<u8>> {
        self.validate()?;
        KagemushaRequestAuthorizationV2::signing_bytes_for_fields(
            &self.authority,
            &self.device_id,
            &self.asset_definition_id,
            self.operation_id,
            self.issued_at_ms,
            self.expires_at_ms,
            self.nonce,
            self.payload_digest,
            self.registration_hash,
            self.platform.label(),
        )
        .map_err(|_| KagemushaProofError)
    }

    fn finalize(
        &self,
        authenticator_data: Vec<u8>,
        signature: KagemushaDeviceSignatureV2,
    ) -> BridgeResult<KagemushaRequestAuthorizationV2> {
        self.validate()?;
        let hardware_assertion = match self.platform {
            KagemushaRequestAuthorizationPlatformV2::AndroidKeyMint
                if authenticator_data.is_empty() =>
            {
                offline::KagemushaOnlineHardwareAssertionV1::AndroidKeyMint(
                    offline::KagemushaAndroidKeyMintHardwareAssertionV1 { signature },
                )
            }
            KagemushaRequestAuthorizationPlatformV2::IosAppAttest
                if (offline::KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_AUTH_DATA_MIN_BYTES_V1
                    ..=offline::KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_AUTH_DATA_MAX_BYTES_V1)
                    .contains(&authenticator_data.len()) =>
            {
                offline::KagemushaOnlineHardwareAssertionV1::IosAppAttest(
                    offline::KagemushaIosAppAttestHardwareAssertionV1 {
                        authenticator_data,
                        signature,
                    },
                )
            }
            _ => return Err(KagemushaProofError),
        };
        let authorization = KagemushaRequestAuthorizationV2 {
            authority: self.authority.clone(),
            device_id: self.device_id.clone(),
            asset_definition_id: self.asset_definition_id.clone(),
            operation_id: self.operation_id,
            issued_at_ms: self.issued_at_ms,
            expires_at_ms: self.expires_at_ms,
            nonce: self.nonce,
            payload_digest: self.payload_digest,
            registration_hash: self.registration_hash,
            hardware_assertion,
        };
        authorization
            .validate_for_payload(self.payload_digest)
            .map_err(|_| KagemushaProofError)?;
        if authorization
            .signing_bytes()
            .map_err(|_| KagemushaProofError)?
            != self.signing_bytes()?
        {
            return Err(KagemushaProofError);
        }
        Ok(authorization)
    }
}

#[doc = "Uniform secret opening for every locally spendable Kagemusha note.\n\nThe archive is local-only: it is never embedded in a payment request,\nbundle, Torii command, acknowledgement, or artifact. Native entrypoints\ndecode it canonically and wipe all three fields before returning."]
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaNoteOpeningV2 {
    spend_key: [u8; 32],
    rho: [u8; 32],
    diversifier: [u8; 32],
}

impl KagemushaNoteOpeningV2 {
    fn validate(&self) -> BridgeResult<()> {
        if self.spend_key == [0; 32] || self.rho == [0; 32] || self.diversifier == [0; 32] {
            return Err(KagemushaProofError);
        }
        Ok(())
    }

    fn zeroize(&mut self) {
        self.spend_key.zeroize();
        self.rho.zeroize();
        self.diversifier.zeroize();
    }
}

impl Drop for KagemushaNoteOpeningV2 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl KagemushaSensitiveArchive for KagemushaNoteOpeningV2 {
    fn zeroize_sensitive(&mut self) {
        self.zeroize();
    }
}

#[doc = "Canonical, domain-separated input to the local redemption-change KDF.\n\nThis archive is never returned to a caller or placed on the wire. It binds\nthe new opening to the exact input note, requested change amount, lifecycle\noperation, and caller-provided fresh entropy. The spend key makes the\nderivation unavailable to code outside the native secret boundary."]
#[derive(norito::Encode)]
struct KagemushaRedemptionChangeOpeningDerivationV4 {
    domain: String,
    chain_id: ChainId,
    asset: AssetDefinitionId,
    input_note_commitment: [u8; 32],
    input_spend_nullifier: [u8; 32],
    input_rho: [u8; 32],
    input_diversifier: [u8; 32],
    change_amount: KagemushaScaledAmountV2,
    operation_id: [u8; 32],
    entropy: [u8; 32],
}

impl Drop for KagemushaRedemptionChangeOpeningDerivationV4 {
    fn drop(&mut self) {
        self.input_note_commitment.zeroize();
        self.input_spend_nullifier.zeroize();
        self.input_rho.zeroize();
        self.input_diversifier.zeroize();
        self.operation_id.zeroize();
        self.entropy.zeroize();
    }
}

/// Canonical local-only C bridge request for a proof-bound V4 change opening.
#[derive(Clone, norito::Encode, norito::Decode)]
struct KagemushaRecursiveSpendRedemptionChangePrepareRequestV4 {
    version: u16,
    bundle: KagemushaRecursiveSpendBundleV4,
    input_opening: KagemushaNoteOpeningV2,
    change_amount: KagemushaScaledAmountV2,
    operation_id: [u8; 32],
    entropy: [u8; 32],
}

impl KagemushaRecursiveSpendRedemptionChangePrepareRequestV4 {
    fn validate(&self) -> BridgeResult<()> {
        if self.version != KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_VERSION_V4
            || self.operation_id == [0; 32]
            || self.entropy == [0; 32]
            || self.operation_id == self.entropy
        {
            return Err(KagemushaProofError);
        }
        self.bundle
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        self.input_opening.validate()?;
        self.change_amount
            .validate()
            .map_err(|_| KagemushaProofError)
    }
}

impl Drop for KagemushaRecursiveSpendRedemptionChangePrepareRequestV4 {
    fn drop(&mut self) {
        self.input_opening.zeroize();
        self.operation_id.zeroize();
        self.entropy.zeroize();
    }
}

/// Canonical secret C bridge result containing the opening and full descriptor.
#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaRecursiveSpendRedemptionChangePrepareResultV4 {
    version: u16,
    opening: KagemushaNoteOpeningV2,
    output: KagemushaSpendableNoteDescriptorV2,
}

fn validate_kagemusha_change_preparation_v4(
    version: u16,
    expected_version: u16,
    opening: &KagemushaNoteOpeningV2,
    output: &KagemushaSpendableNoteDescriptorV2,
) -> BridgeResult<()> {
    if version != expected_version {
        return Err(KagemushaProofError);
    }
    opening.validate()?;
    output
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    if derive_kagemusha_owned_note_v2(&output.chain_id, &output.asset, output.amount, opening)?
        != *output
    {
        return Err(KagemushaProofError);
    }
    Ok(())
}

impl KagemushaRecursiveSpendRedemptionChangePrepareResultV4 {
    fn validate(&self) -> BridgeResult<()> {
        validate_kagemusha_change_preparation_v4(
            self.version,
            KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_VERSION_V4,
            &self.opening,
            &self.output,
        )
    }
}

impl Drop for KagemushaRecursiveSpendRedemptionChangePrepareResultV4 {
    fn drop(&mut self) {
        self.opening.zeroize();
    }
}

#[doc = "Secret-bearing KDF input for ordinary peer-split change.\n\nThis is deliberately distinct from the redemption-change domain. Ordered\ndescriptors and openings, the signed receiver intent, both exact amounts,\nthe operation id, and caller entropy all participate in the derivation."]
#[derive(norito::Encode)]
struct KagemushaPeerSplitChangeOpeningDerivationV4 {
    domain: String,
    input_notes: Vec<KagemushaSpendableNoteDescriptorV2>,
    input_openings: Vec<KagemushaNoteOpeningV2>,
    recipient_request_digest: [u8; 32],
    recipient_output_commitment: [u8; 32],
    payment_amount: KagemushaScaledAmountV2,
    change_amount: KagemushaScaledAmountV2,
    operation_id: [u8; 32],
    entropy: [u8; 32],
}

impl Drop for KagemushaPeerSplitChangeOpeningDerivationV4 {
    fn drop(&mut self) {
        self.recipient_request_digest.zeroize();
        self.recipient_output_commitment.zeroize();
        self.operation_id.zeroize();
        self.entropy.zeroize();
    }
}

/// Canonical local-only C request for ordinary peer-split change preparation.
#[derive(Clone, norito::Encode, norito::Decode)]
struct KagemushaRecursiveSpendPeerSplitChangePrepareRequestV4 {
    version: u16,
    bundles: Vec<KagemushaRecursiveSpendBundleV4>,
    input_openings: Vec<KagemushaNoteOpeningV2>,
    recipient_request: KagemushaRecipientPaymentRequestV2,
    change_amount: KagemushaScaledAmountV2,
    operation_id: [u8; 32],
    entropy: [u8; 32],
}

impl Drop for KagemushaRecursiveSpendPeerSplitChangePrepareRequestV4 {
    fn drop(&mut self) {
        self.operation_id.zeroize();
        self.entropy.zeroize();
    }
}

/// Canonical owned secret result for ordinary peer-split change preparation.
#[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaRecursiveSpendPeerSplitChangePrepareResultV4 {
    version: u16,
    opening: KagemushaNoteOpeningV2,
    output: KagemushaSpendableNoteDescriptorV2,
}

impl KagemushaRecursiveSpendPeerSplitChangePrepareResultV4 {
    fn validate(&self) -> BridgeResult<()> {
        validate_kagemusha_change_preparation_v4(
            self.version,
            KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_VERSION_V4,
            &self.opening,
            &self.output,
        )
    }
}

impl Drop for KagemushaRecursiveSpendPeerSplitChangePrepareResultV4 {
    fn drop(&mut self) {
        self.opening.zeroize();
    }
}

fn validate_kagemusha_note_membership_witness_v2(
    witness: &KagemushaNoteMembershipWitnessV2,
) -> BridgeResult<()> {
    witness
        .validate_structure()
        .map_err(|_| KagemushaProofError)
}

fn kagemusha_confidential_privacy_path_v2(
    path: &KagemushaConfidentialMerklePathV2,
) -> BridgeResult<confidential_v2::ConfidentialMerklePathV2> {
    path.validate_structure().map_err(|_| KagemushaProofError)?;
    Ok(confidential_v2::ConfidentialMerklePathV2 {
        siblings: path.siblings.clone(),
        directions: path.directions.clone(),
        // Native proving always recomputes these nodes. Accepting them from
        // wallet code would create a second, unauthenticated path.
        witness_nodes: Vec::new(),
        root: path.root,
    })
}

fn zeroize_kagemusha_note_membership_witness_v2(witness: &mut KagemushaNoteMembershipWitnessV2) {
    witness.leaf_index.zeroize();
    witness.input_path.siblings.zeroize();
    witness.input_path.directions.zeroize();
    witness.input_path.root.zeroize();
    witness.dummy_input_path.siblings.zeroize();
    witness.dummy_input_path.directions.zeroize();
    witness.dummy_input_path.root.zeroize();
}

impl KagemushaSensitiveArchive for KagemushaNoteMembershipWitnessV2 {
    fn zeroize_sensitive(&mut self) {
        zeroize_kagemusha_note_membership_witness_v2(self);
    }
}

fn validate_kagemusha_append_input_cardinality_v2(
    bundles: usize,
    openings: usize,
    witnesses: usize,
) -> BridgeResult<()> {
    if !(1..=KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2).contains(&bundles)
        || openings != bundles
        || witnesses != bundles
    {
        return Err(KagemushaProofError);
    }
    Ok(())
}

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
fn validate_kagemusha_optional_branch_presence_v2(
    bundle_present: bool,
    witness_present: bool,
) -> BridgeResult<bool> {
    if bundle_present != witness_present {
        return Err(KagemushaProofError);
    }
    Ok(bundle_present)
}

/// One V4 output leaf with an insertion path and a final membership path.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaOutputMembershipLeafPathsV4 {
    leaf_index: u32,
    update_path: KagemushaConfidentialMerklePathV2,
    membership_path: KagemushaConfidentialMerklePathV2,
}

const KAGEMUSHA_OUTPUT_MEMBERSHIP_FRONTIER_VERSION_V4: u16 = 4;
const KAGEMUSHA_FRONTIER_MAX_V4: usize = 4 * 1024;
const KAGEMUSHA_PATHS_MAX_V4: usize = 16 * 1024;

/// Canonical next-zero cursor retained atomically with every ABI-21 branch.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaOutputMembershipFrontierV4 {
    version: u16,
    leaf_index: u32,
    zero_path: KagemushaConfidentialMerklePathV2,
}

impl KagemushaOutputMembershipFrontierV4 {
    fn validate(&self) -> BridgeResult<()> {
        if self.version != KAGEMUSHA_OUTPUT_MEMBERSHIP_FRONTIER_VERSION_V4 {
            return Err(KagemushaProofError);
        }
        self.zero_path
            .validate_for_leaf_index(self.leaf_index)
            .map_err(|_| KagemushaProofError)?;
        let path = kagemusha_confidential_privacy_path_v2(&self.zero_path)?;
        confidential_v2::validate_confidential_next_zero_path_v3(
            usize::try_from(self.leaf_index).map_err(|_| KagemushaProofError)?,
            &path,
        )
        .map(|_| ())
        .map_err(|_| KagemushaProofError)
    }
}

fn kagemusha_output_membership_frontier_from_witness_v4(
    bundle: &KagemushaRecursiveSpendBundleV4,
    witness: &KagemushaNoteMembershipWitnessV2,
) -> BridgeResult<KagemushaOutputMembershipFrontierV4> {
    validate_kagemusha_bundle_shape_v4(bundle)?;
    validate_kagemusha_note_membership_witness_v2(witness)?;
    let statement = &bundle.statement;
    if witness.input_path.root != statement.final_root
        || witness.dummy_input_path.root != statement.final_root
    {
        return Err(KagemushaProofError);
    }
    let input_path = kagemusha_confidential_privacy_path_v2(&witness.input_path)?;
    confidential_v2::validate_confidential_membership_path_v3(
        statement.current_note.note_commitment,
        usize::try_from(witness.leaf_index).map_err(|_| KagemushaProofError)?,
        &input_path,
    )
    .map_err(|_| KagemushaProofError)?;
    let leaf_index = witness
        .dummy_input_path
        .leaf_index()
        .map_err(|_| KagemushaProofError)?;
    if leaf_index != statement.next_zero_leaf_index {
        return Err(KagemushaProofError);
    }
    let frontier = KagemushaOutputMembershipFrontierV4 {
        version: KAGEMUSHA_OUTPUT_MEMBERSHIP_FRONTIER_VERSION_V4,
        leaf_index,
        zero_path: witness.dummy_input_path.clone(),
    };
    frontier.validate()?;
    Ok(frontier)
}

fn kagemusha_output_membership_paths_from_frontier_v4(
    frontier: &KagemushaOutputMembershipFrontierV4,
    recipient_commitment: Option<[u8; 32]>,
    change_commitment: Option<[u8; 32]>,
) -> BridgeResult<KagemushaOutputMembershipPathsV4> {
    frontier.validate()?;
    if recipient_commitment.is_none() && change_commitment.is_none() {
        return Err(KagemushaProofError);
    }
    let commitments = recipient_commitment
        .into_iter()
        .chain(change_commitment)
        .collect::<Vec<_>>();
    let privacy_path = kagemusha_confidential_privacy_path_v2(&frontier.zero_path)?;
    let derived = confidential_v2::derive_confidential_sequential_append_paths_v3(
        usize::try_from(frontier.leaf_index).map_err(|_| KagemushaProofError)?,
        &privacy_path,
        &commitments,
    )
    .map_err(|_| KagemushaProofError)?;
    let to_public_path = |path: confidential_v2::ConfidentialMerklePathV2| {
        let (siblings, directions, _witness_nodes, root) = path.into_parts();
        KagemushaConfidentialMerklePathV2 {
            siblings,
            directions,
            root,
        }
    };
    let mut leaves = derived.leaves.into_iter();
    let recipient = if recipient_commitment.is_some() {
        let leaf = leaves.next().ok_or(KagemushaProofError)?;
        Some(KagemushaOutputMembershipLeafPathsV4 {
            leaf_index: u32::try_from(leaf.leaf_index).map_err(|_| KagemushaProofError)?,
            update_path: to_public_path(leaf.update_path),
            membership_path: to_public_path(leaf.membership_path),
        })
    } else {
        None
    };
    let change = if change_commitment.is_some() {
        let leaf = leaves.next().ok_or(KagemushaProofError)?;
        Some(KagemushaOutputMembershipLeafPathsV4 {
            leaf_index: u32::try_from(leaf.leaf_index).map_err(|_| KagemushaProofError)?,
            update_path: to_public_path(leaf.update_path),
            membership_path: to_public_path(leaf.membership_path),
        })
    } else {
        None
    };
    if leaves.next().is_some() {
        return Err(KagemushaProofError);
    }
    let output = KagemushaOutputMembershipPathsV4 {
        initial_root: derived.initial_root,
        final_root: derived.final_root,
        recipient,
        change,
        dummy_leaf_index: u32::try_from(derived.next_zero_leaf_index)
            .map_err(|_| KagemushaProofError)?,
        dummy_path: to_public_path(derived.next_zero_path),
    };
    let operation = if output.recipient.is_none() {
        KagemushaOutputMembershipOperationV4::RedemptionChange
    } else {
        KagemushaOutputMembershipOperationV4::Split
    };
    output.validate_shape(operation)?;
    Ok(output)
}

impl KagemushaOutputMembershipLeafPathsV4 {
    fn zeroize(&mut self) {
        self.leaf_index.zeroize();
        self.update_path.siblings.zeroize();
        self.update_path.directions.zeroize();
        self.update_path.root.zeroize();
        self.membership_path.siblings.zeroize();
        self.membership_path.directions.zeroize();
        self.membership_path.root.zeroize();
    }

    fn validate_for_final_root(&self, final_root: [u8; 32]) -> BridgeResult<()> {
        self.update_path
            .validate_for_leaf_index(self.leaf_index)
            .map_err(|_| KagemushaProofError)?;
        self.membership_path
            .validate_for_leaf_index(self.leaf_index)
            .map_err(|_| KagemushaProofError)?;
        if self.membership_path.root != final_root {
            return Err(KagemushaProofError);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KagemushaOutputMembershipOperationV4 {
    Init,
    Split,
    RedemptionChange,
}

#[doc = "Exact V4 local output-update witness.\n\nThis intentionally duplicates the stable path-shape checks at the ABI-21\nboundary. V4 never projects into a V3 carrier, so future V4 fields cannot\nbe smuggled through a V3 decoder or silently ignored."]
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaOutputMembershipPathsV4 {
    initial_root: [u8; 32],
    final_root: [u8; 32],
    recipient: Option<KagemushaOutputMembershipLeafPathsV4>,
    change: Option<KagemushaOutputMembershipLeafPathsV4>,
    dummy_leaf_index: u32,
    dummy_path: KagemushaConfidentialMerklePathV2,
}

impl KagemushaOutputMembershipPathsV4 {
    fn validate_shape(&self, operation: KagemushaOutputMembershipOperationV4) -> BridgeResult<()> {
        if self.initial_root == [0; 32]
            || self.final_root == [0; 32]
            || self.initial_root == self.final_root
        {
            return Err(KagemushaProofError);
        }
        self.dummy_path
            .validate_for_leaf_index(self.dummy_leaf_index)
            .map_err(|_| KagemushaProofError)?;
        if self.dummy_path.root != self.final_root {
            return Err(KagemushaProofError);
        }
        if let Some(recipient) = &self.recipient {
            recipient.validate_for_final_root(self.final_root)?;
        }
        if let Some(change) = &self.change {
            change.validate_for_final_root(self.final_root)?;
        }

        match (operation, &self.recipient, &self.change) {
            (KagemushaOutputMembershipOperationV4::Init, Some(recipient), None) => {
                if recipient.update_path.root != self.initial_root {
                    return Err(KagemushaProofError);
                }
            }
            (KagemushaOutputMembershipOperationV4::Split, Some(recipient), change) => {
                if recipient.update_path.root != self.initial_root {
                    return Err(KagemushaProofError);
                }
                if let Some(change) = change
                    && recipient.leaf_index.checked_add(1) != Some(change.leaf_index)
                {
                    return Err(KagemushaProofError);
                }
            }
            (KagemushaOutputMembershipOperationV4::RedemptionChange, None, Some(change)) => {
                if change.update_path.root != self.initial_root {
                    return Err(KagemushaProofError);
                }
            }
            _ => return Err(KagemushaProofError),
        }

        let last_output_index = self
            .change
            .as_ref()
            .map(|leaf| leaf.leaf_index)
            .or_else(|| self.recipient.as_ref().map(|leaf| leaf.leaf_index))
            .ok_or(KagemushaProofError)?;
        if last_output_index.checked_add(1) != Some(self.dummy_leaf_index) {
            return Err(KagemushaProofError);
        }

        let mut occupied = Vec::with_capacity(3);
        if let Some(recipient) = &self.recipient {
            occupied.push(recipient.leaf_index);
        }
        if let Some(change) = &self.change {
            occupied.push(change.leaf_index);
        }
        occupied.push(self.dummy_leaf_index);
        occupied.sort_unstable();
        if occupied.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(KagemushaProofError);
        }
        Ok(())
    }

    fn to_core_witness(
        &self,
        operation: kagemusha_v2::KagemushaOutputMembershipOperationV4,
        recipient_commitment: Option<[u8; 32]>,
        change_commitment: Option<[u8; 32]>,
    ) -> BridgeResult<kagemusha_v2::KagemushaOutputMembershipWitnessV4> {
        use kagemusha_v2::{
            KagemushaOutputMembershipCircuitV4, KagemushaOutputMembershipLeafV4,
            KagemushaOutputMembershipOperationV4 as Operation, KagemushaOutputMembershipWitnessV4,
        };

        let local_operation = match operation {
            Operation::Init => KagemushaOutputMembershipOperationV4::Init,
            Operation::Split => KagemushaOutputMembershipOperationV4::Split,
            Operation::RedemptionChange => KagemushaOutputMembershipOperationV4::RedemptionChange,
        };
        self.validate_shape(local_operation)?;
        let expected_presence = match operation {
            Operation::Init => (true, false),
            Operation::Split => (true, self.change.is_some()),
            Operation::RedemptionChange => (false, true),
        };
        if recipient_commitment.is_some() != expected_presence.0
            || change_commitment.is_some() != expected_presence.1
            || recipient_commitment.is_some() != self.recipient.is_some()
            || change_commitment.is_some() != self.change.is_some()
        {
            return Err(KagemushaProofError);
        }
        let bind_leaf = |paths: &KagemushaOutputMembershipLeafPathsV4, commitment: [u8; 32]| {
            KagemushaOutputMembershipLeafV4 {
                commitment,
                leaf_index: paths.leaf_index,
                update_path: paths.update_path.clone(),
                membership_path: paths.membership_path.clone(),
            }
        };
        let witness = KagemushaOutputMembershipWitnessV4 {
            operation,
            initial_root: self.initial_root,
            final_root: self.final_root,
            recipient: self
                .recipient
                .as_ref()
                .zip(recipient_commitment)
                .map(|(paths, commitment)| bind_leaf(paths, commitment)),
            change: self
                .change
                .as_ref()
                .zip(change_commitment)
                .map(|(paths, commitment)| bind_leaf(paths, commitment)),
            dummy_leaf_index: self.dummy_leaf_index,
            dummy_path: self.dummy_path.clone(),
        };
        KagemushaOutputMembershipCircuitV4::new(witness.clone())
            .and_then(|circuit| circuit.public_instances().map(|_| ()))
            .map_err(|_| KagemushaProofError)?;
        Ok(witness)
    }

    fn for_init_v4(
        &self,
        anchor: &KagemushaRecursiveSpendTopUpAnchorV4,
    ) -> BridgeResult<kagemusha_v2::KagemushaOutputMembershipWitnessV4> {
        use kagemusha_v2::KagemushaOutputMembershipOperationV4;

        if self.initial_root != anchor.initial_root
            || self.final_root != anchor.finalized_root
            || self.recipient.as_ref().map(|leaf| leaf.leaf_index) != Some(anchor.shield_leaf_index)
            || anchor.shield_leaf_index.checked_add(1) != Some(self.dummy_leaf_index)
        {
            return Err(KagemushaProofError);
        }
        self.to_core_witness(
            KagemushaOutputMembershipOperationV4::Init,
            Some(anchor.current_note.note_commitment),
            None,
        )
    }

    fn for_append_v4(
        &self,
        split: &offline::KagemushaRecursiveSpendSplitIntentV4,
    ) -> BridgeResult<kagemusha_v2::KagemushaOutputMembershipWitnessV4> {
        use kagemusha_v2::KagemushaOutputMembershipOperationV4;

        split
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let input_root = split
            .inputs
            .first()
            .map(|input| input.input_root)
            .ok_or(KagemushaProofError)?;
        if self.initial_root != input_root
            || split
                .inputs
                .iter()
                .any(|input| input.input_root != input_root)
            || self.change.is_some() != split.change_output.is_some()
        {
            return Err(KagemushaProofError);
        }
        self.to_core_witness(
            KagemushaOutputMembershipOperationV4::Split,
            Some(split.recipient_output.note_commitment),
            split
                .change_output
                .as_ref()
                .map(|output| output.note_commitment),
        )
    }

    fn for_redemption_change_v4(
        &self,
        redemption: &offline::KagemushaRecursiveSpendRedemptionIntentV4,
    ) -> BridgeResult<kagemusha_v2::KagemushaOutputMembershipWitnessV4> {
        use kagemusha_v2::KagemushaOutputMembershipOperationV4;

        redemption
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let change = redemption
            .change_output
            .as_ref()
            .ok_or(KagemushaProofError)?;
        if self.initial_root != redemption.input_root {
            return Err(KagemushaProofError);
        }
        self.to_core_witness(
            KagemushaOutputMembershipOperationV4::RedemptionChange,
            None,
            Some(change.note_commitment),
        )
    }

    fn note_membership_witness(
        &self,
        leaf: &KagemushaOutputMembershipLeafPathsV4,
    ) -> BridgeResult<KagemushaNoteMembershipWitnessV2> {
        let witness = KagemushaNoteMembershipWitnessV2 {
            leaf_index: leaf.leaf_index,
            input_path: leaf.membership_path.clone(),
            dummy_input_path: self.dummy_path.clone(),
        };
        validate_kagemusha_note_membership_witness_v2(&witness)?;
        Ok(witness)
    }

    fn zeroize(&mut self) {
        self.initial_root.zeroize();
        self.final_root.zeroize();
        if let Some(recipient) = &mut self.recipient {
            recipient.zeroize();
        }
        if let Some(change) = &mut self.change {
            change.zeroize();
        }
        self.dummy_leaf_index.zeroize();
        self.dummy_path.siblings.zeroize();
        self.dummy_path.directions.zeroize();
        self.dummy_path.root.zeroize();
    }
}

impl KagemushaSensitiveArchive for KagemushaOutputMembershipPathsV4 {
    fn zeroize_sensitive(&mut self) {
        self.zeroize();
    }
}

impl Drop for KagemushaOutputMembershipPathsV4 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

fn validate_kagemusha_bundle_shape_v4(
    bundle: &KagemushaRecursiveSpendBundleV4,
) -> BridgeResult<()> {
    use offline::{
        KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2, KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2,
        KAGEMUSHA_RECURSIVE_SPEND_MAX_PROOF_STEPS_V2,
    };

    let statement = &bundle.statement;
    let expected_verifier_key_id = kagemusha_recursive_spend_step_eq_verifier_id_v4(
        statement.artifact_binding.manifest_sha256,
    );
    statement
        .current_note
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    statement
        .artifact_binding
        .validate()
        .map_err(|_| KagemushaProofError)?;
    bundle
        .recursive_proof
        .proof_envelope
        .validate()
        .map_err(|_| KagemushaProofError)?;
    if statement.current_note.chain_id != statement.chain_id
        || statement.current_note.asset != statement.asset
        || statement.current_note.amount.scale != statement.asset_scale
        || statement.final_root == [0; 32]
        || statement.next_zero_leaf_index >= offline::KAGEMUSHA_TOPUP_SHIELD_TREE_CAPACITY_V2
        || statement.topup_anchor_refs.is_empty()
        || statement.topup_anchor_refs.len() > KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2
        || statement.proof_step_count == 0
        || statement.proof_step_count > KAGEMUSHA_RECURSIVE_SPEND_MAX_PROOF_STEPS_V2
        || statement.peer_hop_count > KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2
        || statement.verifier_key_id != expected_verifier_key_id
        || bundle.recursive_proof.verifier_key_id != statement.verifier_key_id
        || bundle.recursive_proof.public_statement_digest == [0; 32]
        || bundle.recursive_proof.proof_envelope.artifact_generation
            != statement.artifact_binding.generation
        || bundle.recursive_proof.proof_envelope.manifest_sha256
            != statement.artifact_binding.manifest_sha256
    {
        return Err(KagemushaProofError);
    }
    let mut previous_ref = None;
    for anchor_ref in &statement.topup_anchor_refs {
        (*anchor_ref).validate().map_err(|_| KagemushaProofError)?;
        if previous_ref.is_some_and(|previous| previous >= *anchor_ref) {
            return Err(KagemushaProofError);
        }
        previous_ref = Some(*anchor_ref);
    }
    let mut previous_claim = None;
    for claim in &statement.branch_claims {
        claim.validate().map_err(|_| KagemushaProofError)?;
        if previous_claim.is_some_and(|previous| previous >= claim) {
            return Err(KagemushaProofError);
        }
        previous_claim = Some(claim);
    }
    Ok(())
}

fn validate_kagemusha_recursive_spend_topup_anchor_shape_v4(
    anchor: &KagemushaRecursiveSpendTopUpAnchorV4,
) -> BridgeResult<()> {
    use offline::KAGEMUSHA_TOPUP_SHIELD_TREE_CAPACITY_V2;

    anchor.amount.validate().map_err(|_| KagemushaProofError)?;
    anchor
        .current_note
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    anchor
        .artifact_binding
        .validate()
        .map_err(|_| KagemushaProofError)?;
    if anchor.version != KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4
        || anchor.asset_scale != anchor.amount.scale
        || anchor.current_note.amount != anchor.amount
        || anchor.asset.account() != &anchor.payer
        || anchor.current_note.chain_id != anchor.chain_id
        || anchor.current_note.asset != *anchor.asset.definition()
        || anchor.initial_root == [0; 32]
        || anchor.finalized_root == [0; 32]
        || anchor.initial_root == anchor.finalized_root
        || anchor.shield_leaf_index >= KAGEMUSHA_TOPUP_SHIELD_TREE_CAPACITY_V2
        || anchor.topup_operation_id == [0; 32]
        || anchor.shield_verifier_id.backend.is_empty()
        || anchor.shield_verifier_id.name.is_empty()
        || anchor.shield_verifier_commitment == [0; 32]
        || anchor.finalized_height == 0
        || anchor.finalized_tx_hash == [0; 32]
        || anchor.anchor_digest == [0; 32]
    {
        return Err(KagemushaProofError);
    }
    Ok(())
}

fn validate_kagemusha_recursive_spend_init_request_shape_v4(
    request: &KagemushaRecursiveSpendInitRequestV4,
) -> BridgeResult<()> {
    validate_kagemusha_recursive_spend_topup_anchor_shape_v4(&request.topup_anchor)?;
    request
        .topup_finality_proof
        .validate_structure()
        .map_err(|_| KagemushaProofError)?;
    request
        .topup_finality_roster_artifact
        .validate_structure()
        .map_err(|_| KagemushaProofError)?;
    request
        .artifact_binding
        .validate()
        .map_err(|_| KagemushaProofError)?;
    let anchor = &request.topup_anchor;
    if request.artifact_binding != anchor.artifact_binding
        || request.topup_finality_proof.anchor.topup_operation_id != anchor.topup_operation_id
        || request.topup_finality_proof.anchor.anchor_digest != anchor.anchor_digest
        || request.topup_finality_proof.commit_qc.height_context.height != anchor.finalized_height
        || request.topup_finality_roster_artifact.chain_id != anchor.chain_id
        || request.topup_finality_roster_artifact.artifact_generation
            != request.artifact_binding.generation
    {
        return Err(KagemushaProofError);
    }
    Ok(())
}

fn validate_kagemusha_recursive_spend_verify_request_shape_v4(
    request: &offline::KagemushaRecursiveSpendVerifyRequestV4,
) -> BridgeResult<()> {
    use offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2;

    validate_kagemusha_bundle_shape_v4(&request.bundle)?;
    request
        .recipient_request
        .validate_at(request.verified_at_ms)
        .map_err(|_| KagemushaProofError)?;
    request
        .artifact_binding
        .validate()
        .map_err(|_| KagemushaProofError)?;
    if request.block_height == 0
        || request.verified_at_ms == 0
        || request.maximum_hops > KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2
        || request.bundle.statement.peer_hop_count > request.maximum_hops
        || request.artifact_binding != request.bundle.statement.artifact_binding
        || request.recipient_request.chain_id != request.bundle.statement.chain_id
        || request.recipient_request.asset != request.bundle.statement.asset
        || request.recipient_request.amount != request.bundle.statement.current_note.amount
    {
        return Err(KagemushaProofError);
    }
    request
        .topup_provenance
        .validate_for_bundle_at(&request.bundle, request.block_height)
        .map_err(|_| KagemushaProofError)?;
    Ok(())
}

/// Secret-bearing V4 initialization archive.
#[derive(Clone, Debug, norito::Encode, norito::Decode)]
struct KagemushaRecursiveSpendInitLocalRequestV4 {
    version: u16,
    request: KagemushaRecursiveSpendInitRequestV4,
    opening: KagemushaNoteOpeningV2,
    output_membership: KagemushaOutputMembershipPathsV4,
}

impl KagemushaRecursiveSpendInitLocalRequestV4 {
    fn validate_shape(&self) -> BridgeResult<()> {
        if self.version != KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4 {
            return Err(KagemushaProofError);
        }
        validate_kagemusha_recursive_spend_init_request_shape_v4(&self.request)?;
        self.opening.validate()?;
        self.output_membership
            .validate_shape(KagemushaOutputMembershipOperationV4::Init)?;
        let anchor = &self.request.topup_anchor;
        if self.output_membership.initial_root != anchor.initial_root
            || self.output_membership.final_root != anchor.finalized_root
            || self
                .output_membership
                .recipient
                .as_ref()
                .map(|leaf| leaf.leaf_index)
                != Some(anchor.shield_leaf_index)
            || anchor.shield_leaf_index.checked_add(1)
                != Some(self.output_membership.dummy_leaf_index)
        {
            return Err(KagemushaProofError);
        }
        Ok(())
    }

    fn zeroize(&mut self) {
        self.opening.zeroize();
        self.output_membership.zeroize();
    }
}

impl Drop for KagemushaRecursiveSpendInitLocalRequestV4 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Secret-bearing V4 append archive.
#[derive(Clone, Debug, norito::Encode, norito::Decode)]
struct KagemushaRecursiveSpendAppendLocalRequestV4 {
    version: u16,
    previous_inputs: Vec<offline::KagemushaRecursiveSpendAppendInputV4>,
    input_openings: Vec<KagemushaNoteOpeningV2>,
    input_membership_witnesses: Vec<KagemushaNoteMembershipWitnessV2>,
    change_opening: Option<KagemushaNoteOpeningV2>,
    output_artifact_binding: KagemushaRecursiveSpendArtifactBindingV4,
    transfer_verifier_id: VerifyingKeyId,
    transfer_verifier_commitment: [u8; 32],
    operation_id: [u8; 32],
    block_height: u64,
    output_membership: KagemushaOutputMembershipPathsV4,
}

impl KagemushaRecursiveSpendAppendLocalRequestV4 {
    fn validate_shape(&self) -> BridgeResult<()> {
        if self.version != KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4 {
            return Err(KagemushaProofError);
        }
        validate_kagemusha_append_input_cardinality_v2(
            self.previous_inputs.len(),
            self.input_openings.len(),
            self.input_membership_witnesses.len(),
        )?;
        self.output_artifact_binding
            .validate()
            .map_err(|_| KagemushaProofError)?;
        if self.operation_id == [0; 32]
            || self.block_height == 0
            || self.transfer_verifier_commitment == [0; 32]
            || self.transfer_verifier_id.backend.as_str() != iroha_core::zk::ZK_BACKEND_HALO2_IPA
            || self.transfer_verifier_id.name != offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2
        {
            return Err(KagemushaProofError);
        }

        let first_statement = &self.previous_inputs[0].previous_bundle.statement;
        let mut parent_digests = HashSet::with_capacity(self.previous_inputs.len());
        let mut consumed_material = HashSet::with_capacity(self.previous_inputs.len() * 2);
        for ((input, opening), witness) in self
            .previous_inputs
            .iter()
            .zip(&self.input_openings)
            .zip(&self.input_membership_witnesses)
        {
            validate_kagemusha_bundle_shape_v4(&input.previous_bundle)?;
            opening.validate()?;
            let statement = &input.previous_bundle.statement;
            witness
                .validate_for_statement_v4(statement)
                .map_err(|_| KagemushaProofError)?;
            let canonical =
                norito::to_bytes(&input.previous_bundle).map_err(|_| KagemushaProofError)?;
            let digest: [u8; 32] = Sha256::digest(canonical).into();
            if statement.chain_id != first_statement.chain_id
                || statement.asset != first_statement.asset
                || statement.asset_scale != first_statement.asset_scale
                || statement.final_root != first_statement.final_root
                || statement.next_zero_leaf_index != first_statement.next_zero_leaf_index
                || statement.artifact_binding != self.output_artifact_binding
                || witness.input_path.root != statement.final_root
                || witness.dummy_input_path.root != statement.final_root
                || opening.spend_key != self.input_openings[0].spend_key
                || !parent_digests.insert(digest)
                || !consumed_material.insert(statement.current_note.note_commitment)
                || !consumed_material.insert(statement.current_note.spend_nullifier)
            {
                return Err(KagemushaProofError);
            }
        }
        if let Some(change) = &self.change_opening {
            change.validate()?;
            if change.spend_key == self.input_openings[0].spend_key
                || self
                    .input_openings
                    .iter()
                    .any(|input| change.rho == input.rho || change.rho == input.diversifier)
            {
                return Err(KagemushaProofError);
            }
        }
        self.output_membership
            .validate_shape(KagemushaOutputMembershipOperationV4::Split)?;
        let input_root = self.previous_inputs[0].previous_bundle.statement.final_root;
        if self.output_membership.initial_root != input_root
            || self
                .output_membership
                .recipient
                .as_ref()
                .map(|leaf| leaf.leaf_index)
                != Some(first_statement.next_zero_leaf_index)
            || self.output_membership.change.is_some() != self.change_opening.is_some()
        {
            return Err(KagemushaProofError);
        }
        self.merged_topup_provenance()?;
        Ok(())
    }

    fn merged_topup_provenance(&self) -> BridgeResult<KagemushaRecursiveSpendTopUpProvenanceV4> {
        KagemushaRecursiveSpendTopUpProvenanceV4::merge_for_append_inputs(
            &self.previous_inputs,
            self.block_height,
        )
        .map_err(|_| KagemushaProofError)
    }

    fn validate_for_recipient_request(
        &self,
        recipient_request: &KagemushaRecipientPaymentRequestV2,
        verified_at_ms: u64,
    ) -> BridgeResult<()> {
        self.validate_shape()?;
        recipient_request
            .validate_at(verified_at_ms)
            .map_err(|_| KagemushaProofError)?;
        let first = &self.previous_inputs[0].previous_bundle.statement;
        let total = self
            .previous_inputs
            .iter()
            .try_fold(0_u128, |total, input| {
                total
                    .checked_add(
                        input
                            .previous_bundle
                            .statement
                            .current_note
                            .amount
                            .atomic_units,
                    )
                    .ok_or(KagemushaProofError)
            })?;
        if recipient_request.chain_id != first.chain_id
            || recipient_request.asset != first.asset
            || recipient_request.amount.scale != first.asset_scale
            || recipient_request.amount.atomic_units > total
            || (recipient_request.amount.atomic_units == total) != self.change_opening.is_none()
        {
            return Err(KagemushaProofError);
        }
        Ok(())
    }

    fn zeroize(&mut self) {
        for opening in &mut self.input_openings {
            opening.zeroize();
        }
        for witness in &mut self.input_membership_witnesses {
            zeroize_kagemusha_note_membership_witness_v2(witness);
        }
        if let Some(change) = &mut self.change_opening {
            change.zeroize();
        }
        self.output_membership.zeroize();
    }
}

impl Drop for KagemushaRecursiveSpendAppendLocalRequestV4 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Secret-bearing V4 redemption archive.
#[derive(Clone, Debug, norito::Encode, norito::Decode)]
struct KagemushaRecursiveSpendRedeemLocalRequestV4 {
    version: u16,
    bundle: KagemushaRecursiveSpendBundleV4,
    topup_provenance: KagemushaRecursiveSpendTopUpProvenanceV4,
    input_opening: KagemushaNoteOpeningV2,
    input_membership_witness: KagemushaNoteMembershipWitnessV2,
    recipient: AccountId,
    public_amount: KagemushaScaledAmountV2,
    change_opening: Option<KagemushaNoteOpeningV2>,
    unshield_verifier_id: VerifyingKeyId,
    unshield_verifier_commitment: [u8; 32],
    block_height: u64,
    operation_id: [u8; 32],
    change_output_membership: Option<KagemushaOutputMembershipPathsV4>,
}

impl KagemushaRecursiveSpendRedeemLocalRequestV4 {
    fn validate_shape(&self) -> BridgeResult<()> {
        if self.version != KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4 {
            return Err(KagemushaProofError);
        }
        validate_kagemusha_bundle_shape_v4(&self.bundle)?;
        self.topup_provenance
            .validate_for_bundle(&self.bundle)
            .map_err(|_| KagemushaProofError)?;
        self.input_opening.validate()?;
        self.input_membership_witness
            .validate_for_statement_v4(&self.bundle.statement)
            .map_err(|_| KagemushaProofError)?;
        self.public_amount
            .validate()
            .map_err(|_| KagemushaProofError)?;
        if let Some(change) = &self.change_opening {
            change.validate()?;
            if change.spend_key != self.input_opening.spend_key {
                return Err(KagemushaProofError);
            }
        }
        let input_amount = self.bundle.statement.current_note.amount.atomic_units;
        if self.operation_id == [0; 32]
            || self.block_height == 0
            || self.unshield_verifier_commitment == [0; 32]
            || self.public_amount.scale != self.bundle.statement.asset_scale
            || self.public_amount.atomic_units == 0
            || self.public_amount.atomic_units > input_amount
            || self.input_membership_witness.input_path.root != self.bundle.statement.final_root
            || (self.public_amount.atomic_units == input_amount) != self.change_opening.is_none()
            || self.unshield_verifier_id.backend.as_str() != iroha_core::zk::ZK_BACKEND_HALO2_IPA
            || self.unshield_verifier_id.name != offline::KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2
        {
            return Err(KagemushaProofError);
        }
        match (
            self.change_opening.is_some(),
            &self.change_output_membership,
        ) {
            (false, None) => Ok(()),
            (true, Some(membership)) => {
                membership
                    .validate_shape(KagemushaOutputMembershipOperationV4::RedemptionChange)?;
                if membership.initial_root != self.bundle.statement.final_root {
                    return Err(KagemushaProofError);
                }
                if membership.change.as_ref().map(|leaf| leaf.leaf_index)
                    != Some(self.bundle.statement.next_zero_leaf_index)
                {
                    return Err(KagemushaProofError);
                }
                Ok(())
            }
            _ => Err(KagemushaProofError),
        }
    }

    fn zeroize(&mut self) {
        self.input_opening.zeroize();
        zeroize_kagemusha_note_membership_witness_v2(&mut self.input_membership_witness);
        if let Some(change) = &mut self.change_opening {
            change.zeroize();
        }
        if let Some(membership) = &mut self.change_output_membership {
            membership.zeroize();
        }
    }
}

impl Drop for KagemushaRecursiveSpendRedeemLocalRequestV4 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Versioned V4 public terminal-verification archive.
#[derive(Clone, Debug, norito::Encode, norito::Decode)]
struct KagemushaRecursiveSpendVerifyLocalRequestV4 {
    version: u16,
    request: offline::KagemushaRecursiveSpendVerifyRequestV4,
}

impl KagemushaRecursiveSpendVerifyLocalRequestV4 {
    fn validate_shape(&self) -> BridgeResult<()> {
        if self.version != KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4 {
            return Err(KagemushaProofError);
        }
        validate_kagemusha_recursive_spend_verify_request_shape_v4(&self.request)
    }
}

/// Secret-bearing, local-only request for constructing the zero-input shield
/// transition used by a recursive Kagemusha top-up. This archive never goes
/// to Torii and is zeroized immediately after the native prover returns.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaTopUpShieldBuildRequestV4 {
    version: u16,
    chain_id: ChainId,
    asset: AssetId,
    amount: KagemushaScaledAmountV2,
    payer: AccountId,
    operation_id: [u8; 32],
    opening: KagemushaNoteOpeningV2,
    leaf_index: u32,
    zero_path: KagemushaTopUpZeroPathV2,
    shield_verifier_id: VerifyingKeyId,
    shield_verifier_commitment: [u8; 32],
    artifact_binding: KagemushaRecursiveSpendArtifactBindingV4,
}

/// Bounded authoritative next-zero path returned by `/v1/zk/merkle-path`.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
struct KagemushaTopUpZeroPathV2 {
    siblings: Vec<[u8; 32]>,
    directions: Vec<u8>,
    root: [u8; 32],
}

impl KagemushaTopUpZeroPathV2 {
    fn zeroize(&mut self) {
        self.siblings.zeroize();
        self.directions.zeroize();
        self.root.zeroize();
    }
}

impl KagemushaTopUpShieldBuildRequestV4 {
    fn zeroize(&mut self) {
        self.operation_id.zeroize();
        self.opening.zeroize();
        self.zero_path.zeroize();
    }
}

impl Drop for KagemushaTopUpShieldBuildRequestV4 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

fn kagemusha_topup_shield_build_unsigned_from_archive_v4(
    request_archive: &[u8],
) -> BridgeResult<KagemushaRecursiveSpendTopUpUnsignedV4> {
    use iroha_core::zk::{
        ZK_BACKEND_HALO2_IPA,
        confidential_v2::{
            ConfidentialMerklePathV2, KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
            build_kagemusha_topup_shield_proof_v2, kagemusha_topup_shield_v2_vk_box,
        },
        hash_vk,
    };
    use offline::{
        KagemushaRecursiveSpendTopUpUnsignedV4, KagemushaSpendableNoteDescriptorV2,
        KagemushaTopUpShieldEvidenceV2,
    };

    let mut request: KagemushaTopUpShieldBuildRequestV4 =
        decode_canonical_kagemusha_archive(request_archive)?;
    let outcome = (|| {
        if request.version != KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4 {
            return Err(KagemushaProofError);
        }
        let _installed =
            require_kagemusha_recursive_spend_artifact_binding_v4(&request.artifact_binding)?;
        request.amount.validate().map_err(|_| KagemushaProofError)?;
        request.opening.validate()?;
        if request.asset.account() != &request.payer
            || request.asset.definition().to_string().is_empty()
            || request.zero_path.siblings.len() != confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2
            || request.zero_path.directions.len() != request.zero_path.siblings.len()
            || request.zero_path.root == [0; 32]
            || request.shield_verifier_id.backend.as_str() != ZK_BACKEND_HALO2_IPA
            || request.shield_verifier_commitment == [0; 32]
        {
            return Err(KagemushaProofError);
        }
        let vk_box = kagemusha_topup_shield_v2_vk_box().map_err(|_| KagemushaProofError)?;
        if hash_vk(&vk_box) != request.shield_verifier_commitment {
            return Err(KagemushaProofError);
        }
        let mut path = ConfidentialMerklePathV2 {
            siblings: request.zero_path.siblings.clone(),
            directions: request.zero_path.directions.clone(),
            witness_nodes: Vec::new(),
            root: request.zero_path.root,
        };
        let proof_result = build_kagemusha_topup_shield_proof_v2(
            &request.chain_id,
            &request.asset.definition().to_string(),
            &request.payer.to_string(),
            request.operation_id,
            request.amount.atomic_units,
            request.amount.scale,
            &request.opening.spend_key,
            request.opening.rho,
            request.opening.diversifier,
            request.leaf_index,
            &path,
            KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
            &vk_box,
        );
        path.siblings.zeroize();
        path.directions.zeroize();
        path.witness_nodes.zeroize();
        path.root.zeroize();
        let proof = proof_result.map_err(|_| KagemushaProofError)?;
        let mut attachment = ProofAttachment::new_ref(
            ZK_BACKEND_HALO2_IPA.into(),
            proof.proof,
            request.shield_verifier_id.clone(),
        );
        attachment.vk_commitment = Some(request.shield_verifier_commitment);
        let unsigned = KagemushaRecursiveSpendTopUpUnsignedV4 {
            version: offline::KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
            asset: request.asset.clone(),
            amount: request.amount,
            current_note: KagemushaSpendableNoteDescriptorV2 {
                chain_id: request.chain_id.clone(),
                asset: request.asset.definition().clone(),
                note_commitment: proof.output_commitment,
                spend_nullifier: proof.spend_nullifier,
                amount: request.amount,
            },
            shield_evidence: KagemushaTopUpShieldEvidenceV2 {
                initial_root: proof.initial_root,
                finalized_root: proof.finalized_root,
                leaf_index: proof.leaf_index,
                proof: attachment,
            },
            artifact_binding: request.artifact_binding.clone(),
            operation_id: request.operation_id,
        };
        unsigned
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        Ok(unsigned)
    })();
    request.zeroize();
    outcome
}

fn kagemusha_recursive_spend_artifact_registry_v4()
-> &'static Mutex<HashMap<u64, Arc<Mutex<KagemushaRecursiveSpendArtifactIngestV4>>>> {
    KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_REGISTRY_V4.get_or_init(|| Mutex::new(HashMap::new()))
}

const fn is_kagemusha_recursive_spend_artifact_handle_v4(handle: u64) -> bool {
    handle & !KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_COUNTER_MASK_V4
        == KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_NAMESPACE_V4
        && handle & KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_COUNTER_MASK_V4 != 0
}

fn kagemusha_recursive_spend_installed_artifact_set_registry_v4()
-> &'static Mutex<Option<Arc<KagemushaRecursiveSpendInstalledArtifactSetV4>>> {
    KAGEMUSHA_RECURSIVE_SPEND_INSTALLED_ARTIFACT_SET_V4.get_or_init(|| Mutex::new(None))
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn kagemusha_candidate_evidence_lab_artifact_registry_v4()
-> &'static Mutex<HashMap<u64, Arc<Mutex<KagemushaCandidateEvidenceLabArtifactIngestV4>>>> {
    KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_REGISTRY_V4.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn kagemusha_candidate_evidence_lab_installed_registry_v4()
-> &'static Mutex<Option<Arc<KagemushaCandidateEvidenceLabInstalledArtifactSetV4>>> {
    KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_INSTALLED_ARTIFACT_SET_V4.get_or_init(|| Mutex::new(None))
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
const fn is_kagemusha_candidate_evidence_lab_artifact_handle_v4(handle: u64) -> bool {
    handle & !KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_COUNTER_MASK_V4
        == KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_HANDLE_NAMESPACE_V4
        && handle & KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_COUNTER_MASK_V4 != 0
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn require_kagemusha_candidate_evidence_lab_preproduction_v4() -> BridgeResult<()> {
    if offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE {
        return Err(KagemushaUnavailableError);
    }
    Ok(())
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn require_kagemusha_candidate_evidence_lab_installed_v4()
-> BridgeResult<Arc<KagemushaCandidateEvidenceLabInstalledArtifactSetV4>> {
    // The lab is deliberately usable only before the production promotion
    // constant is enabled. Feature selection must never broaden production.
    require_kagemusha_candidate_evidence_lab_preproduction_v4()?;
    let installed = kagemusha_candidate_evidence_lab_installed_registry_v4()
        .lock()
        .map_err(|_| KagemushaArtifactError)?
        .clone()
        .ok_or(KagemushaArtifactError)?;
    installed.validate_live_inventory()?;
    Ok(installed)
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn require_kagemusha_candidate_evidence_lab_artifact_binding_v4(
    binding: &KagemushaRecursiveSpendArtifactBindingV4,
) -> BridgeResult<Arc<KagemushaCandidateEvidenceLabInstalledArtifactSetV4>> {
    binding.validate().map_err(|_| KagemushaArtifactError)?;
    let installed = require_kagemusha_candidate_evidence_lab_installed_v4()?;
    if binding.generation != installed.manifest().generation
        || binding.manifest_sha256 != installed.manifest_sha256
    {
        return Err(KagemushaArtifactError);
    }
    Ok(installed)
}

fn require_kagemusha_recursive_spend_production_promotion_v4() -> BridgeResult<()> {
    if !offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE {
        return Err(KagemushaUnavailableError);
    }
    Ok(())
}

fn require_kagemusha_recursive_spend_installed_artifact_set_v4()
-> BridgeResult<Arc<KagemushaRecursiveSpendInstalledArtifactSetV4>> {
    require_kagemusha_recursive_spend_production_promotion_v4()?;
    let installed = kagemusha_recursive_spend_installed_artifact_set_registry_v4()
        .lock()
        .map_err(|_| KagemushaArtifactError)?
        .clone()
        .ok_or(KagemushaArtifactError)?;
    installed.validate_live_inventory()?;
    Ok(installed)
}

fn require_kagemusha_recursive_spend_artifact_binding_v4(
    binding: &KagemushaRecursiveSpendArtifactBindingV4,
) -> BridgeResult<Arc<KagemushaRecursiveSpendInstalledArtifactSetV4>> {
    binding.validate().map_err(|_| KagemushaArtifactError)?;
    let installed = require_kagemusha_recursive_spend_installed_artifact_set_v4()?;
    if binding.generation != installed.manifest().generation
        || binding.manifest_sha256 != installed.manifest_sha256
    {
        return Err(KagemushaArtifactError);
    }
    Ok(installed)
}

#[derive(Clone, Copy)]
enum KagemushaArtifactModeV4 {
    Production,
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    CandidateLab,
}

fn require_kagemusha_artifact_binding_v4(
    mode: KagemushaArtifactModeV4,
    binding: &KagemushaRecursiveSpendArtifactBindingV4,
) -> BridgeResult<Arc<dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync>> {
    let installed: Arc<dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync> = match mode {
        KagemushaArtifactModeV4::Production => {
            require_kagemusha_recursive_spend_artifact_binding_v4(binding)?
        }
        #[cfg(feature = "kagemusha-candidate-evidence-lab")]
        KagemushaArtifactModeV4::CandidateLab => {
            require_kagemusha_candidate_evidence_lab_artifact_binding_v4(binding)?
        }
    };
    Ok(installed)
}

fn validate_kagemusha_recursive_spend_release_context_v4(
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
    chain_id: &ChainId,
    asset: &iroha_data_model::asset::id::AssetDefinitionId,
    asset_scale: u32,
    block_height: u64,
    requires_new_issuance: bool,
) -> BridgeResult<()> {
    installed.validate_live_inventory()?;
    let manifest = installed.manifest();
    if block_height == 0
        || &manifest.chain_id != chain_id
        || &manifest.asset != asset
        || manifest.asset_scale != asset_scale
        || block_height < manifest.activation_height
        || (requires_new_issuance && block_height >= manifest.withdrawal_height)
    {
        return Err(KagemushaArtifactError);
    }
    Ok(())
}

fn open_kagemusha_recursive_spend_artifact_v4()
-> BridgeResult<(File, Option<File>, Option<tempfile::TempPath>)> {
    // POSIX targets pin an O_RDONLY descriptor to this empty create-new inode
    // and unlink its name before any caller can stream artifact bytes. The
    // non-POSIX fallback retains the private path only until finalization.
    let named = tempfile::Builder::new()
        .prefix(".iroha-krv4-")
        .tempfile()
        .map_err(|_| KagemushaArtifactError)?;
    let (writable, staging_path) = named.into_parts();

    #[cfg(unix)]
    {
        let (writable, read_only) =
            pin_and_unlink_kagemusha_recursive_spend_artifact_v4(writable, staging_path, 0)?;
        Ok((writable, Some(read_only), None))
    }

    #[cfg(not(unix))]
    {
        Ok((writable, None, Some(staging_path)))
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn open_kagemusha_candidate_evidence_lab_artifact_v4() -> BridgeResult<File> {
    tempfile::tempfile().map_err(|_| KagemushaArtifactError)
}

#[cfg(unix)]
fn kagemusha_recursive_spend_file_is_read_only_v4(file: &File) -> bool {
    use std::os::fd::AsRawFd as _;

    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    flags >= 0 && flags & libc::O_ACCMODE == libc::O_RDONLY
}

#[cfg(not(unix))]
fn kagemusha_recursive_spend_file_is_read_only_v4(_file: &File) -> bool {
    // Non-POSIX finalization closes the writable handle before reopening the
    // retained create-new path with read-only OpenOptions.
    true
}

#[cfg(unix)]
fn require_private_kagemusha_recursive_spend_artifact_inode_v4(
    file: &File,
    expected_size: u64,
    expected_links: u64,
) -> BridgeResult<std::fs::Metadata> {
    use std::os::unix::fs::MetadataExt as _;

    let metadata = file.metadata().map_err(|_| KagemushaArtifactError)?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o7777 != 0o600
        || metadata.nlink() != expected_links
        || metadata.len() != expected_size
    {
        return Err(KagemushaArtifactError);
    }
    Ok(metadata)
}

fn require_sealed_kagemusha_recursive_spend_artifact_v4(
    file: &File,
    expected_size: u64,
) -> BridgeResult<()> {
    if !kagemusha_recursive_spend_file_is_read_only_v4(file) {
        return Err(KagemushaArtifactError);
    }
    #[cfg(unix)]
    {
        require_private_kagemusha_recursive_spend_artifact_inode_v4(file, expected_size, 0)?;
    }
    #[cfg(not(unix))]
    if file.metadata().map_err(|_| KagemushaArtifactError)?.len() != expected_size {
        return Err(KagemushaArtifactError);
    }
    Ok(())
}

#[cfg(unix)]
fn pin_and_unlink_kagemusha_recursive_spend_artifact_v4(
    writable: File,
    staging_path: tempfile::TempPath,
    expected_size: u64,
) -> BridgeResult<(File, File)> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};

    let original =
        require_private_kagemusha_recursive_spend_artifact_inode_v4(&writable, expected_size, 1)?;
    let read_only = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&staging_path)
        .map_err(|_| KagemushaArtifactError)?;
    let reopened =
        require_private_kagemusha_recursive_spend_artifact_inode_v4(&read_only, expected_size, 1)?;
    if original.dev() != reopened.dev()
        || original.ino() != reopened.ino()
        || !kagemusha_recursive_spend_file_is_read_only_v4(&read_only)
    {
        return Err(KagemushaArtifactError);
    }

    staging_path.close().map_err(|_| KagemushaArtifactError)?;
    let anonymous_writable =
        require_private_kagemusha_recursive_spend_artifact_inode_v4(&writable, expected_size, 0)?;
    let anonymous_read_only =
        require_private_kagemusha_recursive_spend_artifact_inode_v4(&read_only, expected_size, 0)?;
    if anonymous_writable.dev() != original.dev()
        || anonymous_writable.ino() != original.ino()
        || anonymous_read_only.dev() != original.dev()
        || anonymous_read_only.ino() != original.ino()
    {
        return Err(KagemushaArtifactError);
    }
    Ok((writable, read_only))
}

fn seal_kagemusha_recursive_spend_artifact_read_only_v4(
    artifact: &mut KagemushaRecursiveSpendArtifactIngestV4,
) -> BridgeResult<()> {
    if artifact.ready || artifact.failed || artifact.sealed_read_only || artifact.file.is_none() {
        return Err(KagemushaArtifactError);
    }
    #[cfg(unix)]
    if artifact.retained_read_only.is_none() || artifact.staging_path.is_some() {
        return Err(KagemushaArtifactError);
    }
    #[cfg(not(unix))]
    if artifact.retained_read_only.is_some() || artifact.staging_path.is_none() {
        return Err(KagemushaArtifactError);
    }
    let writable = artifact.file.take().ok_or(KagemushaArtifactError)?;
    let retained_read_only = artifact.retained_read_only.take();
    let staging_path = artifact.staging_path.take();
    let expected_size = artifact.descriptor.size_bytes;

    let mut read_only = reopen_kagemusha_recursive_spend_artifact_read_only_v4(
        writable,
        retained_read_only,
        staging_path,
        expected_size,
    )?;
    read_only
        .seek(SeekFrom::Start(0))
        .map_err(|_| KagemushaArtifactError)?;
    artifact.file = Some(read_only);
    artifact.sealed_read_only = true;
    Ok(())
}

fn reopen_kagemusha_recursive_spend_artifact_read_only_v4(
    writable: File,
    retained_read_only: Option<File>,
    staging_path: Option<tempfile::TempPath>,
    expected_size: u64,
) -> BridgeResult<File> {
    #[cfg(unix)]
    let read_only = {
        use std::os::unix::fs::MetadataExt as _;

        if staging_path.is_some() {
            return Err(KagemushaArtifactError);
        }
        let read_only = retained_read_only.ok_or(KagemushaArtifactError)?;
        let original = require_private_kagemusha_recursive_spend_artifact_inode_v4(
            &writable,
            expected_size,
            0,
        )?;
        let reopened = require_private_kagemusha_recursive_spend_artifact_inode_v4(
            &read_only,
            expected_size,
            0,
        )?;
        if original.dev() != reopened.dev()
            || original.ino() != reopened.ino()
            || !kagemusha_recursive_spend_file_is_read_only_v4(&read_only)
        {
            return Err(KagemushaArtifactError);
        }
        drop(writable);
        let retained = require_private_kagemusha_recursive_spend_artifact_inode_v4(
            &read_only,
            expected_size,
            0,
        )?;
        if retained.dev() != original.dev() || retained.ino() != original.ino() {
            return Err(KagemushaArtifactError);
        }
        read_only
    };

    #[cfg(not(unix))]
    let read_only = {
        if retained_read_only.is_some() {
            return Err(KagemushaArtifactError);
        }
        let staging_path = staging_path.ok_or(KagemushaArtifactError)?;
        // Windows does not allow reopening tempfile's exclusive writable
        // handle. Close it first, then reopen the still-owned create-new path
        // read-only and immediately remove the path.
        drop(writable);
        let read_only = OpenOptions::new()
            .read(true)
            .open(&staging_path)
            .map_err(|_| KagemushaArtifactError)?;
        if read_only
            .metadata()
            .map_err(|_| KagemushaArtifactError)?
            .len()
            != expected_size
        {
            return Err(KagemushaArtifactError);
        }
        staging_path.close().map_err(|_| KagemushaArtifactError)?;
        read_only
    };

    Ok(read_only)
}

fn close_kagemusha_recursive_spend_artifact_v4(
    artifact: &Arc<Mutex<KagemushaRecursiveSpendArtifactIngestV4>>,
) {
    match artifact.lock() {
        Ok(mut artifact) => {
            drop(artifact.file.take());
            drop(artifact.retained_read_only.take());
            drop(artifact.staging_path.take());
        }
        Err(poisoned) => {
            let mut artifact = poisoned.into_inner();
            drop(artifact.file.take());
            drop(artifact.retained_read_only.take());
            drop(artifact.staging_path.take());
        }
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn close_kagemusha_candidate_evidence_lab_artifact_v4(
    artifact: &Arc<Mutex<KagemushaCandidateEvidenceLabArtifactIngestV4>>,
) {
    match artifact.lock() {
        Ok(mut artifact) => drop(artifact.file.take()),
        Err(poisoned) => {
            let mut artifact = poisoned.into_inner();
            drop(artifact.file.take());
        }
    }
}

fn validate_kagemusha_artifact_file_contents_v4(
    file: &mut File,
    expected_size: u64,
    expected_framed_sha256: [u8; 32],
) -> BridgeResult<()> {
    if file.metadata().map_err(|_| KagemushaArtifactError)?.len() != expected_size {
        return Err(KagemushaArtifactError);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| KagemushaArtifactError)?;
    let mut framed_sha256 = Sha256::new();
    let mut remaining = expected_size;
    let mut buffer = [0_u8; 64 * 1024];
    while remaining != 0 {
        let take = usize::try_from(remaining.min(buffer.len() as u64))
            .map_err(|_| KagemushaArtifactError)?;
        file.read_exact(&mut buffer[..take])
            .map_err(|_| KagemushaArtifactError)?;
        framed_sha256.update(&buffer[..take]);
        remaining -= take as u64;
    }
    let mut trailing = [0_u8; 1];
    if file
        .read(&mut trailing)
        .map_err(|_| KagemushaArtifactError)?
        != 0
        || <[u8; 32]>::from(framed_sha256.finalize()) != expected_framed_sha256
    {
        return Err(KagemushaArtifactError);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| KagemushaArtifactError)?;
    Ok(())
}

fn validate_kagemusha_recursive_spend_artifact_spool_v4(
    artifact: &mut KagemushaRecursiveSpendArtifactIngestV4,
) -> BridgeResult<()> {
    artifact
        .manifest
        .validate()
        .map_err(|_| KagemushaArtifactError)?;
    artifact
        .state
        .descriptor
        .validate()
        .map_err(|_| KagemushaArtifactError)?;
    let canonical_manifest =
        norito::to_bytes(&artifact.manifest).map_err(|_| KagemushaArtifactError)?;
    if artifact.manifest_sha256 == [0; 32]
        || <[u8; 32]>::from(Sha256::digest(&canonical_manifest)) != artifact.manifest_sha256
    {
        return Err(KagemushaArtifactError);
    }
    let expected_size = artifact.state.descriptor.size_bytes;
    let expected_framed_sha256 = artifact.state.descriptor.sha256;
    if artifact.sealed_read_only {
        if artifact.retained_read_only.is_some() || artifact.staging_path.is_some() {
            return Err(KagemushaArtifactError);
        }
    } else {
        #[cfg(unix)]
        if artifact.retained_read_only.is_none() || artifact.staging_path.is_some() {
            return Err(KagemushaArtifactError);
        }
        #[cfg(not(unix))]
        if artifact.retained_read_only.is_some() || artifact.staging_path.is_none() {
            return Err(KagemushaArtifactError);
        }
    }
    let file = artifact.state.file.as_mut().ok_or(KagemushaArtifactError)?;
    if artifact.sealed_read_only {
        require_sealed_kagemusha_recursive_spend_artifact_v4(file, expected_size)?;
    } else {
        file.flush()
            .and_then(|()| file.sync_all())
            .map_err(|_| KagemushaArtifactError)?;
    }
    // Finalization has no authenticated release envelope yet, so it only
    // verifies the exact bytes retained by this pinned spool. Installation
    // later performs the canonical KRV4 parse under the authenticated release
    // before consuming any handle or rotating the active generation.
    validate_kagemusha_artifact_file_contents_v4(file, expected_size, expected_framed_sha256)
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn validate_kagemusha_candidate_evidence_lab_artifact_spool_v4(
    artifact: &mut KagemushaCandidateEvidenceLabArtifactIngestV4,
) -> BridgeResult<()> {
    artifact
        .candidate
        .validate()
        .map_err(|_| KagemushaArtifactError)?;
    artifact
        .descriptor
        .validate()
        .map_err(|_| KagemushaArtifactError)?;
    let candidate_sha256 = artifact
        .candidate
        .sha256()
        .map_err(|_| KagemushaArtifactError)?;
    let canonical_manifest =
        norito::to_bytes(&artifact.candidate.manifest).map_err(|_| KagemushaArtifactError)?;
    if artifact.candidate_sha256 == [0; 32]
        || artifact.manifest_sha256 == [0; 32]
        || candidate_sha256 != artifact.candidate_sha256
        || <[u8; 32]>::from(Sha256::digest(canonical_manifest)) != artifact.manifest_sha256
    {
        return Err(KagemushaArtifactError);
    }
    let expected_size = artifact.state.descriptor.size_bytes;
    let expected_framed_sha256 = artifact.state.descriptor.sha256;
    let file = artifact.state.file.as_mut().ok_or(KagemushaArtifactError)?;
    file.flush()
        .and_then(|()| file.sync_all())
        .map_err(|_| KagemushaArtifactError)?;
    validate_kagemusha_artifact_file_contents_v4(file, expected_size, expected_framed_sha256)
}

fn kagemusha_recipient_payment_request_signing_bytes_v2(
    payload_archive: &[u8],
) -> BridgeResult<Vec<u8>> {
    let payload = decode_canonical_kagemusha_archive::<
        KagemushaRecipientPaymentRequestSigningPayloadV2,
    >(payload_archive)?;
    payload.signing_bytes().map_err(|_| KagemushaProofError)
}

#[derive(Debug, Clone, norito::Encode, norito::Decode)]
struct KagemushaRecipientOutputProverMaterialV2 {
    amount: u128,
    rho: [u8; 32],
    owner_tag: [u8; 32],
}

fn kagemusha_recipient_output_derive_v2(
    request_archive: &[u8],
    opening_archive: &[u8],
) -> BridgeResult<offline::KagemushaRecipientOutputDerivationResultV2> {
    use iroha_core::zk::confidential_v2;
    use offline::{
        KagemushaRecipientOutputDerivationRequestV2, KagemushaRecipientOutputDerivationResultV2,
        KagemushaSpendableNoteDescriptorV2,
    };

    let request = decode_canonical_kagemusha_archive::<KagemushaRecipientOutputDerivationRequestV2>(
        request_archive,
    )?;
    request.validate().map_err(|_| KagemushaProofError)?;
    let mut opening: KagemushaNoteOpeningV2 = decode_canonical_kagemusha_archive(opening_archive)?;
    let outcome = (|| {
        opening.validate()?;
        let chain_id = request.chain_id.to_string();
        let asset_id = request.asset.to_string();
        let owner_tag = Zeroizing::new(
            confidential_v2::derive_confidential_owner_tag_v2_with_diversifier(
                &opening.spend_key,
                opening.diversifier,
            )
            .map_err(|_| KagemushaProofError)?,
        );
        let commitment = confidential_v2::derive_confidential_note_v2(
            &asset_id,
            request.amount.atomic_units,
            opening.rho,
            *owner_tag,
        )
        .map_err(|_| KagemushaProofError)?;
        let nullifier = confidential_v2::derive_confidential_nullifier_v2(
            &chain_id,
            &asset_id,
            &opening.spend_key,
            opening.rho,
        );
        let prover_material = norito::to_bytes(&KagemushaRecipientOutputProverMaterialV2 {
            amount: request.amount.atomic_units,
            rho: opening.rho,
            owner_tag: *owner_tag,
        })
        .map_err(|_| KagemushaProofError)?;
        let result = KagemushaRecipientOutputDerivationResultV2 {
            recipient_output: KagemushaSpendableNoteDescriptorV2 {
                chain_id: request.chain_id.clone(),
                asset: request.asset.clone(),
                note_commitment: commitment,
                spend_nullifier: nullifier,
                amount: request.amount,
            },
            sender_output_prover_material: prover_material,
        };
        result
            .validate_for_request(&request)
            .map_err(|_| KagemushaProofError)?;
        Ok(result)
    })();
    opening.zeroize();
    outcome
}

fn derive_kagemusha_owned_note_v2(
    chain_id: &ChainId,
    asset: &AssetDefinitionId,
    amount: KagemushaScaledAmountV2,
    opening: &KagemushaNoteOpeningV2,
) -> BridgeResult<KagemushaSpendableNoteDescriptorV2> {
    use iroha_core::zk::confidential_v2;

    opening.validate()?;
    amount.validate().map_err(|_| KagemushaProofError)?;
    let owner_tag = Zeroizing::new(
        confidential_v2::derive_confidential_owner_tag_v2_with_diversifier(
            &opening.spend_key,
            opening.diversifier,
        )
        .map_err(|_| KagemushaProofError)?,
    );
    let asset_id = asset.to_string();
    let note = KagemushaSpendableNoteDescriptorV2 {
        chain_id: chain_id.clone(),
        asset: asset.clone(),
        note_commitment: confidential_v2::derive_confidential_note_v2(
            &asset_id,
            amount.atomic_units,
            opening.rho,
            *owner_tag,
        )
        .map_err(|_| KagemushaProofError)?,
        spend_nullifier: confidential_v2::derive_confidential_nullifier_v2(
            chain_id.as_str(),
            &asset_id,
            &opening.spend_key,
            opening.rho,
        ),
        amount,
    };
    note.validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    Ok(note)
}

fn prepare_kagemusha_redemption_change_opening_v4(
    bundle: &KagemushaRecursiveSpendBundleV4,
    input_opening: &KagemushaNoteOpeningV2,
    change_amount: KagemushaScaledAmountV2,
    operation_id: &[u8; 32],
    entropy: &[u8; 32],
) -> BridgeResult<KagemushaRecursiveSpendRedemptionChangePrepareResultV4> {
    bundle
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    derive_kagemusha_redemption_change_opening_v4(
        &bundle.statement.chain_id,
        &bundle.statement.asset,
        &bundle.statement.current_note,
        input_opening,
        change_amount,
        operation_id,
        entropy,
    )
}

fn derive_kagemusha_redemption_change_opening_v4(
    chain_id: &ChainId,
    asset: &AssetDefinitionId,
    input_note: &KagemushaSpendableNoteDescriptorV2,
    input_opening: &KagemushaNoteOpeningV2,
    change_amount: KagemushaScaledAmountV2,
    operation_id: &[u8; 32],
    entropy: &[u8; 32],
) -> BridgeResult<KagemushaRecursiveSpendRedemptionChangePrepareResultV4> {
    use confidential_v2::default_confidential_diversifier_v2;

    input_opening.validate()?;
    input_note
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    change_amount.validate().map_err(|_| KagemushaProofError)?;
    if *operation_id == [0; 32]
        || *entropy == [0; 32]
        || entropy == operation_id
        || &input_note.chain_id != chain_id
        || &input_note.asset != asset
        || change_amount.scale != input_note.amount.scale
        || change_amount.atomic_units >= input_note.amount.atomic_units
    {
        return Err(KagemushaProofError);
    }
    let expected_input =
        derive_kagemusha_owned_note_v2(chain_id, asset, input_note.amount, input_opening)?;
    if expected_input != *input_note {
        return Err(KagemushaProofError);
    }

    let derivation = KagemushaRedemptionChangeOpeningDerivationV4 {
        domain: KAGEMUSHA_REDEMPTION_CHANGE_OPENING_DERIVATION_DOMAIN_V4.to_owned(),
        chain_id: chain_id.clone(),
        asset: asset.clone(),
        input_note_commitment: input_note.note_commitment,
        input_spend_nullifier: input_note.spend_nullifier,
        input_rho: input_opening.rho,
        input_diversifier: input_opening.diversifier,
        change_amount,
        operation_id: *operation_id,
        entropy: *entropy,
    };
    let canonical = Zeroizing::new(norito::to_bytes(&derivation).map_err(|_| KagemushaProofError)?);
    let rho = Zeroizing::new(
        *blake3::keyed_hash(&input_opening.spend_key, canonical.as_slice()).as_bytes(),
    );
    let diversifier = default_confidential_diversifier_v2();
    if *rho == [0; 32] || *rho == input_opening.rho || *rho == diversifier {
        return Err(KagemushaProofError);
    }
    let opening = KagemushaNoteOpeningV2 {
        spend_key: input_opening.spend_key,
        rho: *rho,
        diversifier,
    };
    opening.validate()?;
    let output = derive_kagemusha_owned_note_v2(chain_id, asset, change_amount, &opening)?;
    if output.note_commitment == input_note.note_commitment
        || output.spend_nullifier == input_note.spend_nullifier
    {
        return Err(KagemushaProofError);
    }
    let result = KagemushaRecursiveSpendRedemptionChangePrepareResultV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_VERSION_V4,
        opening,
        output,
    };
    result.validate()?;
    Ok(result)
}

fn prepare_kagemusha_peer_split_change_opening_v4(
    bundles: &[KagemushaRecursiveSpendBundleV4],
    input_openings: &[KagemushaNoteOpeningV2],
    recipient_request: &KagemushaRecipientPaymentRequestV2,
    change_amount: KagemushaScaledAmountV2,
    operation_id: &[u8; 32],
    entropy: &[u8; 32],
) -> BridgeResult<KagemushaRecursiveSpendPeerSplitChangePrepareResultV4> {
    use confidential_v2::default_confidential_diversifier_v2;

    if bundles.is_empty()
        || bundles.len() > KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2
        || bundles.len() != input_openings.len()
        || *operation_id == [0; 32]
        || *entropy == [0; 32]
        || operation_id == entropy
    {
        return Err(KagemushaProofError);
    }
    recipient_request
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    change_amount.validate().map_err(|_| KagemushaProofError)?;

    let first_statement = &bundles[0].statement;
    let mut total_atomic_units = 0_u128;
    let mut input_notes = Vec::with_capacity(bundles.len());
    for (index, (bundle, opening)) in bundles.iter().zip(input_openings).enumerate() {
        bundle
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        opening.validate()?;
        let statement = &bundle.statement;
        if statement.chain_id != first_statement.chain_id
            || statement.asset != first_statement.asset
            || statement.asset_scale != first_statement.asset_scale
            || statement.final_root != first_statement.final_root
            || statement.next_zero_leaf_index != first_statement.next_zero_leaf_index
            || statement.artifact_binding != first_statement.artifact_binding
            || statement.verifier_key_id != first_statement.verifier_key_id
            || statement.current_note.chain_id != statement.chain_id
            || statement.current_note.asset != statement.asset
            || statement.current_note.amount.scale != statement.asset_scale
            || opening.spend_key != input_openings[0].spend_key
        {
            return Err(KagemushaProofError);
        }
        let expected_note = derive_kagemusha_owned_note_v2(
            &statement.chain_id,
            &statement.asset,
            statement.current_note.amount,
            opening,
        )?;
        if expected_note != statement.current_note {
            return Err(KagemushaProofError);
        }
        if bundles[..index].iter().any(|prior| {
            prior.statement.current_note.note_commitment == statement.current_note.note_commitment
                || prior.statement.current_note.spend_nullifier
                    == statement.current_note.spend_nullifier
        }) {
            return Err(KagemushaProofError);
        }
        total_atomic_units = total_atomic_units
            .checked_add(statement.current_note.amount.atomic_units)
            .ok_or(KagemushaProofError)?;
        input_notes.push(statement.current_note.clone());
    }

    let payment_amount = recipient_request.amount();
    let recipient_output = recipient_request.recipient_output();
    if recipient_request.chain_id() != &first_statement.chain_id
        || recipient_request.asset() != &first_statement.asset
        || payment_amount.scale != first_statement.asset_scale
        || change_amount.scale != first_statement.asset_scale
        || change_amount.atomic_units >= total_atomic_units
        || payment_amount
            .atomic_units
            .checked_add(change_amount.atomic_units)
            != Some(total_atomic_units)
        || recipient_output.chain_id != first_statement.chain_id
        || recipient_output.asset != first_statement.asset
        || recipient_output.amount != payment_amount
    {
        return Err(KagemushaProofError);
    }
    let recipient_request_digest = recipient_request
        .digest()
        .map_err(|_| KagemushaProofError)?;
    let derivation = KagemushaPeerSplitChangeOpeningDerivationV4 {
        domain: KAGEMUSHA_PEER_SPLIT_CHANGE_OPENING_DERIVATION_DOMAIN_V4.to_owned(),
        input_notes,
        input_openings: input_openings.to_vec(),
        recipient_request_digest,
        recipient_output_commitment: recipient_output.note_commitment,
        payment_amount,
        change_amount,
        operation_id: *operation_id,
        entropy: *entropy,
    };
    let canonical = Zeroizing::new(norito::to_bytes(&derivation).map_err(|_| KagemushaProofError)?);
    let spend_key = Zeroizing::new(blake3::derive_key(
        KAGEMUSHA_PEER_SPLIT_CHANGE_SPEND_KEY_DERIVATION_CONTEXT_V4,
        canonical.as_slice(),
    ));
    let rho = Zeroizing::new(*blake3::keyed_hash(&spend_key, canonical.as_slice()).as_bytes());
    let diversifier = default_confidential_diversifier_v2();
    if *spend_key == [0; 32]
        || *rho == [0; 32]
        || *rho == *spend_key
        || *rho == diversifier
        || input_openings.iter().any(|opening| {
            *spend_key == opening.spend_key || *rho == opening.rho || *rho == opening.diversifier
        })
    {
        return Err(KagemushaProofError);
    }
    let opening = KagemushaNoteOpeningV2 {
        spend_key: *spend_key,
        rho: *rho,
        diversifier,
    };
    opening.validate()?;
    let output = derive_kagemusha_owned_note_v2(
        &first_statement.chain_id,
        &first_statement.asset,
        change_amount,
        &opening,
    )?;
    if output.note_commitment == recipient_output.note_commitment
        || output.spend_nullifier == recipient_output.spend_nullifier
        || bundles.iter().any(|bundle| {
            output.note_commitment == bundle.statement.current_note.note_commitment
                || output.spend_nullifier == bundle.statement.current_note.spend_nullifier
        })
    {
        return Err(KagemushaProofError);
    }
    let result = KagemushaRecursiveSpendPeerSplitChangePrepareResultV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_VERSION_V4,
        opening,
        output,
    };
    result.validate()?;
    Ok(result)
}

fn require_kagemusha_confidential_verifier_v2(
    id: &VerifyingKeyId,
    commitment: [u8; 32],
    expected_name: &str,
    vk_box: &iroha_data_model::proof::VerifyingKeyBox,
) -> BridgeResult<()> {
    use iroha_core::zk::{ZK_BACKEND_HALO2_IPA, hash_vk};

    if id.backend.as_str() != ZK_BACKEND_HALO2_IPA
        || id.name != expected_name
        || commitment == [0; 32]
        || hash_vk(vk_box) != commitment
    {
        return Err(KagemushaProofError);
    }
    Ok(())
}

fn kagemusha_recursive_spend_step_eq_verifier_id_v4(manifest_sha256: [u8; 32]) -> VerifyingKeyId {
    offline::kagemusha_recursive_spend_verifier_key_id_v4(
        KagemushaPastaCycleParityV1::StepEq,
        manifest_sha256,
    )
}

fn kagemusha_encode_u32_scalar_v4(value: u32) -> [u8; 32] {
    let mut encoded = [0_u8; 32];
    encoded[..4].copy_from_slice(&value.to_le_bytes());
    encoded
}

fn kagemusha_recursive_spend_init_operation_v4(
    request: &KagemushaRecursiveSpendInitRequestV4,
    statement: &KagemushaRecursiveSpendPublicStatementV4,
    output_membership: &kagemusha_v2::KagemushaOutputMembershipWitnessV4,
) -> BridgeResult<kagemusha_v2::KagemushaStepOperationVectorV4> {
    use iroha_core::zk::{
        confidential_v2::{
            KagemushaTopUpShieldPublicInputsV2, derive_confidential_asset_tag_v3,
            derive_confidential_chain_tag_v3, derive_kagemusha_topup_operation_tag_v3,
            derive_kagemusha_topup_payer_tag_v3,
        },
        kagemusha_v2::KagemushaStepOperationVectorV4,
    };
    use offline::kagemusha_confidential_amount_encoding_v2;

    let anchor = &request.topup_anchor;
    let topup = KagemushaTopUpShieldPublicInputsV2 {
        output_commitment: anchor.current_note.note_commitment,
        spend_nullifier: anchor.current_note.spend_nullifier,
        initial_root: anchor.initial_root,
        finalized_root: anchor.finalized_root,
        atomic_amount: kagemusha_confidential_amount_encoding_v2(anchor.amount.atomic_units),
        asset_scale: kagemusha_encode_u32_scalar_v4(anchor.asset_scale),
        leaf_index: kagemusha_encode_u32_scalar_v4(anchor.shield_leaf_index),
        asset_tag: derive_confidential_asset_tag_v3(&anchor.asset.definition().to_string())
            .map_err(|_| KagemushaProofError)?,
        chain_tag: derive_confidential_chain_tag_v3(anchor.chain_id.as_str())
            .map_err(|_| KagemushaProofError)?,
        payer_tag: derive_kagemusha_topup_payer_tag_v3(&anchor.payer.to_string())
            .map_err(|_| KagemushaProofError)?,
        operation_tag: derive_kagemusha_topup_operation_tag_v3(&anchor.topup_operation_id)
            .map_err(|_| KagemushaProofError)?,
    };
    KagemushaStepOperationVectorV4::from_init_v4(request, statement, &topup, output_membership)
        .map_err(|_| KagemushaProofError)
}

fn kagemusha_recursive_spend_init_statement_v4(
    request: &KagemushaRecursiveSpendInitRequestV4,
    next_zero_leaf_index: u32,
) -> BridgeResult<KagemushaRecursiveSpendPublicStatementV4> {
    use offline::{KagemushaRecursiveSpendBranchClaimV2, KagemushaRecursiveSpendPublicStatementV4};

    request
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    let anchor = &request.topup_anchor;
    let anchor_ref = anchor.compact_ref().map_err(|_| KagemushaProofError)?;
    let statement = KagemushaRecursiveSpendPublicStatementV4 {
        chain_id: anchor.chain_id.clone(),
        asset: anchor.asset.definition().clone(),
        asset_scale: anchor.asset_scale,
        final_root: anchor.finalized_root,
        next_zero_leaf_index,
        topup_anchor_refs: vec![anchor_ref],
        proof_step_count: 1,
        peer_hop_count: 0,
        current_note: anchor.current_note.clone(),
        branch_claims: vec![
            KagemushaRecursiveSpendBranchClaimV2::root(anchor.anchor_digest)
                .map_err(|_| KagemushaProofError)?,
        ],
        transition: None,
        artifact_binding: request.artifact_binding.clone(),
        verifier_key_id: kagemusha_recursive_spend_step_eq_verifier_id_v4(
            request.artifact_binding.manifest_sha256,
        ),
    };
    statement
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    Ok(statement)
}

fn kagemusha_recursive_spend_append_statement_v4(
    split: &offline::KagemushaRecursiveSpendSplitIntentV4,
    branch: offline::KagemushaRecursiveSpendBranchV2,
    final_root: [u8; 32],
    next_zero_leaf_index: u32,
) -> BridgeResult<KagemushaRecursiveSpendPublicStatementV4> {
    use offline::{
        KagemushaRecursiveSpendBranchV2, KagemushaRecursiveSpendPeerSplitTransitionV4,
        KagemushaRecursiveSpendPublicStatementV4, KagemushaRecursiveSpendTransitionV4,
    };

    split
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    let current_note = match branch {
        KagemushaRecursiveSpendBranchV2::Recipient => split.recipient_output.clone(),
        KagemushaRecursiveSpendBranchV2::Change => {
            split.change_output.clone().ok_or(KagemushaProofError)?
        }
    };
    let parent_max_proof_step_count = split
        .inputs
        .iter()
        .map(|input| input.proof_step_count)
        .max()
        .ok_or(KagemushaProofError)?;
    let parent_max_peer_hop_count = split
        .inputs
        .iter()
        .map(|input| input.peer_hop_count)
        .max()
        .ok_or(KagemushaProofError)?;
    let transition = KagemushaRecursiveSpendPeerSplitTransitionV4 {
        binding_digest: split.binding_digest().map_err(|_| KagemushaProofError)?,
        branch,
        recipient_request_digest: split.recipient_request_digest,
        operation_id: split.operation_id,
        parent_max_proof_step_count,
        parent_max_peer_hop_count,
    };
    let statement = KagemushaRecursiveSpendPublicStatementV4 {
        chain_id: split.chain_id.clone(),
        asset: split.asset.clone(),
        asset_scale: split.asset_scale,
        final_root,
        next_zero_leaf_index,
        topup_anchor_refs: split.topup_anchor_refs.clone(),
        proof_step_count: parent_max_proof_step_count
            .checked_add(1)
            .ok_or(KagemushaProofError)?,
        peer_hop_count: parent_max_peer_hop_count
            .checked_add(1)
            .ok_or(KagemushaProofError)?,
        current_note,
        branch_claims: split
            .output_branch_claims(branch)
            .map_err(|_| KagemushaProofError)?,
        transition: Some(KagemushaRecursiveSpendTransitionV4::PeerSplit(transition)),
        artifact_binding: split.output_artifact_binding.clone(),
        verifier_key_id: kagemusha_recursive_spend_step_eq_verifier_id_v4(
            split.output_artifact_binding.manifest_sha256,
        ),
    };
    statement
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    Ok(statement)
}

fn kagemusha_recursive_spend_redemption_change_statement_v4(
    redemption: &offline::KagemushaRecursiveSpendRedemptionIntentV4,
    final_root: [u8; 32],
    next_zero_leaf_index: u32,
) -> BridgeResult<KagemushaRecursiveSpendPublicStatementV4> {
    use offline::{
        KagemushaRecursiveSpendPublicStatementV4,
        KagemushaRecursiveSpendRedemptionChangeTransitionV4, KagemushaRecursiveSpendTransitionV4,
    };

    redemption
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    let current_note = redemption
        .change_output
        .clone()
        .ok_or(KagemushaProofError)?;
    let artifact_binding = redemption
        .change_artifact_binding
        .clone()
        .ok_or(KagemushaProofError)?;
    let transition = KagemushaRecursiveSpendRedemptionChangeTransitionV4 {
        binding_digest: redemption
            .binding_digest()
            .map_err(|_| KagemushaProofError)?,
        parent_bundle_digest: redemption.parent_bundle_digest,
        operation_id: redemption.operation_id,
        parent_proof_step_count: redemption.parent_proof_step_count,
        parent_peer_hop_count: redemption.parent_peer_hop_count,
    };
    let verifier_key_id =
        kagemusha_recursive_spend_step_eq_verifier_id_v4(artifact_binding.manifest_sha256);
    let statement = KagemushaRecursiveSpendPublicStatementV4 {
        chain_id: redemption.chain_id.clone(),
        asset: redemption.asset.clone(),
        asset_scale: redemption.input_note.amount.scale,
        final_root,
        next_zero_leaf_index,
        topup_anchor_refs: redemption.parent_topup_anchor_refs.clone(),
        proof_step_count: redemption
            .parent_proof_step_count
            .checked_add(1)
            .ok_or(KagemushaProofError)?,
        peer_hop_count: redemption.parent_peer_hop_count,
        current_note,
        branch_claims: redemption
            .change_branch_claims()
            .map_err(|_| KagemushaProofError)?,
        transition: Some(KagemushaRecursiveSpendTransitionV4::RedemptionChange(
            transition,
        )),
        artifact_binding,
        verifier_key_id,
    };
    statement
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    Ok(statement)
}

fn kagemusha_recursive_spend_pair_bytes_v4(
    bundle: &KagemushaRecursiveSpendBundleV4,
) -> BridgeResult<&[u8]> {
    bundle
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    Ok(&bundle.recursive_proof.proof_envelope.proof.bytes)
}

fn build_kagemusha_recursive_spend_bundle_v4(
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
    statement: KagemushaRecursiveSpendPublicStatementV4,
    operation: &kagemusha_v2::KagemushaStepOperationVectorV4,
    pair_bytes: Vec<u8>,
) -> BridgeResult<KagemushaRecursiveSpendBundleV4> {
    use kagemusha_v2::KagemushaRecursiveSpendStateVectorV2;
    use offline::{
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_PROOF_ENVELOPE_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STATE_BOUNDARY_VERSION_V2, KagemushaPastaCycleArtifactKindV4,
        KagemushaPastaCycleParityV1, KagemushaPastaCycleProofEnvelopeV4,
        KagemushaRecursiveSpendBundleV4, KagemushaRecursiveSpendProofV4,
        KagemushaRecursiveSpendStateBoundaryV2,
    };

    installed.validate_live_inventory()?;
    statement
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    let manifest = installed.manifest();
    let step_eq = manifest
        .profiles
        .iter()
        .find(|profile| profile.parity == KagemushaPastaCycleParityV1::StepEq)
        .ok_or(KagemushaArtifactError)?;
    let step_ep = manifest
        .profiles
        .iter()
        .find(|profile| profile.parity == KagemushaPastaCycleParityV1::StepEp)
        .ok_or(KagemushaArtifactError)?;
    let verifier_key_sha256 = |profile: &offline::KagemushaPastaCycleProofProfileV4| {
        profile
            .artifacts
            .iter()
            .find(|artifact| artifact.kind == KagemushaPastaCycleArtifactKindV4::VerifyingKey)
            .map(|artifact| artifact.payload_sha256)
            .ok_or(KagemushaArtifactError)
    };
    let state = KagemushaRecursiveSpendStateVectorV2::from_statement_v4(&statement)
        .map_err(|_| KagemushaProofError)?;
    let proof_backend = manifest
        .proof_backend
        .parse()
        .map_err(|_| KagemushaArtifactError)?;
    let envelope = KagemushaPastaCycleProofEnvelopeV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_PROOF_ENVELOPE_VERSION_V4,
        proof_backend: manifest.proof_backend.clone(),
        transcript_profile: manifest.transcript_profile.clone(),
        step_eq_circuit_id: step_eq.circuit_id.clone(),
        step_ep_circuit_id: step_ep.circuit_id.clone(),
        artifact_generation: manifest.generation.clone(),
        manifest_sha256: installed.manifest_sha256(),
        step_eq_parameter_generation: step_eq.parameter_generation.clone(),
        step_ep_parameter_generation: step_ep.parameter_generation.clone(),
        step_eq_circuit_params_sha256: step_eq
            .circuit_params_sha256()
            .map_err(|_| KagemushaArtifactError)?,
        step_ep_circuit_params_sha256: step_ep
            .circuit_params_sha256()
            .map_err(|_| KagemushaArtifactError)?,
        step_eq_verifier_key_sha256: verifier_key_sha256(step_eq)?,
        step_ep_verifier_key_sha256: verifier_key_sha256(step_ep)?,
        state_boundary: KagemushaRecursiveSpendStateBoundaryV2 {
            layout_version: KAGEMUSHA_RECURSIVE_SPEND_STATE_BOUNDARY_VERSION_V2,
            state_limbs: state.limbs.to_vec(),
        },
        proof: ProofBox::new(proof_backend, pair_bytes),
    };
    installed.validate_proof_envelope(&envelope)?;
    let public_statement_digest = statement.digest().map_err(|_| KagemushaProofError)?;
    let verifier_key_id = statement.verifier_key_id.clone();
    let bundle = KagemushaRecursiveSpendBundleV4 {
        statement,
        operation: operation.into(),
        recursive_proof: KagemushaRecursiveSpendProofV4 {
            verifier_key_id,
            public_statement_digest,
            proof_envelope: envelope,
        },
    };
    bundle
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    Ok(bundle)
}

fn execute_kagemusha_recursive_spend_init_v4(
    local: &KagemushaRecursiveSpendInitLocalRequestV4,
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
) -> BridgeResult<KagemushaRecursiveSpendInitResultV4> {
    use KagemushaRecursiveSpendInitResultV4;

    local.validate_shape()?;
    let anchor = &local.request.topup_anchor;
    let expected_note = derive_kagemusha_owned_note_v2(
        &anchor.chain_id,
        anchor.asset.definition(),
        anchor.amount,
        &local.opening,
    )?;
    if expected_note != anchor.current_note {
        return Err(KagemushaProofError);
    }
    installed.verify_topup_finality(
        &local.request.topup_finality_proof,
        &local.request.topup_finality_roster_artifact,
        anchor,
    )?;
    let output_membership = local.output_membership.for_init_v4(anchor)?;
    let insertion = local
        .output_membership
        .recipient
        .as_ref()
        .ok_or(KagemushaProofError)?;
    let zero_path = kagemusha_confidential_privacy_path_v2(&insertion.update_path)?;
    let statement = kagemusha_recursive_spend_init_statement_v4(
        &local.request,
        output_membership.dummy_leaf_index,
    )?;
    let expected_operation = kagemusha_recursive_spend_init_operation_v4(
        &local.request,
        &statement,
        &output_membership,
    )?;
    let prover = installed.runtime_prover()?;
    let pair_bytes = prover
        .prove_init_v4(
            &local.request,
            &statement,
            &local.opening.spend_key,
            local.opening.rho,
            local.opening.diversifier,
            &zero_path,
            &output_membership,
        )
        .map_err(|_| KagemushaProofError)?;
    drop(prover);
    let bundle = build_kagemusha_recursive_spend_bundle_v4(
        installed,
        statement,
        &expected_operation,
        pair_bytes,
    )?;
    let verifier = installed.runtime_verifier()?;
    verifier
        .verify_bundle_operation_v4(&bundle, &expected_operation)
        .map_err(|_| KagemushaProofError)?;
    drop(verifier);
    let membership_witness = local.output_membership.note_membership_witness(insertion)?;
    let topup_provenance = KagemushaRecursiveSpendTopUpProvenanceV4 {
        topup_finality_roster_artifact: local.request.topup_finality_roster_artifact.clone(),
        topup_finality_evidence: vec![KagemushaRecursiveSpendTopUpFinalityEvidenceV4 {
            topup_anchor: local.request.topup_anchor.clone(),
            topup_finality_proof: local.request.topup_finality_proof.clone(),
        }],
    };
    let result = KagemushaRecursiveSpendInitResultV4 {
        public_statement_digest: bundle.recursive_proof.public_statement_digest,
        bundle,
        membership_witness,
        topup_provenance,
    };
    result
        .validate_for_request(&local.request)
        .map_err(|_| KagemushaProofError)?;
    Ok(result)
}

fn execute_kagemusha_recursive_spend_append_v4(
    local: &KagemushaRecursiveSpendAppendLocalRequestV4,
    recipient_request: &KagemushaRecipientPaymentRequestV2,
    verified_at_ms: u64,
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
) -> BridgeResult<KagemushaRecursiveSpendSplitResultV4> {
    use iroha_core::zk::{
        ZK_BACKEND_HALO2_IPA,
        confidential_v2::{
            CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID, ConfidentialTransferInputV2,
            ConfidentialTransferOutputV2, build_confidential_transfer_proof_v2_with_paths,
            confidential_transfer_v2_vk_box, parse_transfer_public_inputs,
        },
        kagemusha_v2::{KagemushaStepOperationVectorV4, KagemushaStepTransferPublicV4},
    };
    use offline::{
        KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2, KagemushaRecursiveSpendAppendRequestV4,
        KagemushaRecursiveSpendBranchV2, KagemushaRecursiveSpendInputBranchV2,
        KagemushaRecursiveSpendSplitIntentV4, KagemushaRecursiveSpendSplitResultV4,
    };

    local.validate_for_recipient_request(recipient_request, verified_at_ms)?;
    let topup_provenance = local.merged_topup_provenance()?;
    verify_kagemusha_topup_provenance_against_installed_v4(&topup_provenance, installed)?;
    let recipient_digest = recipient_request
        .digest()
        .map_err(|_| KagemushaProofError)?;
    let mut ordered = local
        .previous_inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            input
                .previous_bundle
                .digest()
                .map(|digest| (digest, index))
                .map_err(|_| KagemushaProofError)
        })
        .collect::<BridgeResult<Vec<_>>>()?;
    ordered.sort_unstable_by_key(|(digest, _)| *digest);
    if ordered.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(KagemushaProofError);
    }

    let first = &local.previous_inputs[ordered[0].1]
        .previous_bundle
        .statement;
    if recipient_request.chain_id != first.chain_id
        || recipient_request.asset != first.asset
        || recipient_request.amount.scale != first.asset_scale
    {
        return Err(KagemushaProofError);
    }
    let spend_key = Zeroizing::new(local.input_openings[ordered[0].1].spend_key);
    let mut total = 0_u128;
    let mut inputs = Vec::with_capacity(ordered.len());
    let mut input_paths = Vec::with_capacity(2);
    let mut split_inputs = Vec::with_capacity(ordered.len());
    let mut topup_anchor_refs = std::collections::BTreeSet::new();
    for (digest, index) in &ordered {
        let bundle = &local.previous_inputs[*index].previous_bundle;
        let statement = &bundle.statement;
        let opening = &local.input_openings[*index];
        let membership = &local.input_membership_witnesses[*index];
        let expected_note = derive_kagemusha_owned_note_v2(
            &statement.chain_id,
            &statement.asset,
            statement.current_note.amount,
            opening,
        )?;
        if statement.chain_id != first.chain_id
            || statement.asset != first.asset
            || statement.asset_scale != first.asset_scale
            || statement.final_root != first.final_root
            || statement.artifact_binding != local.output_artifact_binding
            || opening.spend_key != *spend_key
            || expected_note != statement.current_note
            || membership.input_path.root != statement.final_root
            || membership.dummy_input_path.root != statement.final_root
        {
            return Err(KagemushaProofError);
        }
        total = total
            .checked_add(statement.current_note.amount.atomic_units)
            .ok_or(KagemushaProofError)?;
        inputs.push(ConfidentialTransferInputV2 {
            amount: statement.current_note.amount.atomic_units,
            rho: opening.rho,
            diversifier: opening.diversifier,
            leaf_index: usize::try_from(membership.leaf_index).map_err(|_| KagemushaProofError)?,
        });
        input_paths.push(kagemusha_confidential_privacy_path_v2(
            &membership.input_path,
        )?);
        split_inputs.push(KagemushaRecursiveSpendInputBranchV2 {
            bundle_digest: *digest,
            input_note: statement.current_note.clone(),
            branch_claims: statement.branch_claims.clone(),
            input_root: statement.final_root,
            proof_step_count: statement.proof_step_count,
            peer_hop_count: statement.peer_hop_count,
        });
        topup_anchor_refs.extend(statement.topup_anchor_refs.iter().copied());
    }
    if inputs.len() == 1 {
        input_paths.push(kagemusha_confidential_privacy_path_v2(
            &local.input_membership_witnesses[ordered[0].1].dummy_input_path,
        )?);
    }
    if input_paths.len() != 2 || recipient_request.amount.atomic_units > total {
        return Err(KagemushaProofError);
    }

    let mut recipient_material: KagemushaRecipientOutputProverMaterialV2 =
        decode_canonical_kagemusha_archive(&recipient_request.sender_output_prover_material)?;
    let result = (|| {
        if recipient_material.amount != recipient_request.amount.atomic_units
            || recipient_material.rho == [0; 32]
            || recipient_material.owner_tag == [0; 32]
        {
            return Err(KagemushaProofError);
        }
        let asset_id = first.asset.to_string();
        let recipient_commitment = confidential_v2::derive_confidential_note_v2(
            &asset_id,
            recipient_material.amount,
            recipient_material.rho,
            recipient_material.owner_tag,
        )
        .map_err(|_| KagemushaProofError)?;
        if recipient_commitment != recipient_request.recipient_output.note_commitment {
            return Err(KagemushaProofError);
        }
        let mut outputs = vec![ConfidentialTransferOutputV2 {
            amount: recipient_material.amount,
            rho: recipient_material.rho,
            owner_tag: recipient_material.owner_tag,
        }];
        let change_amount = total
            .checked_sub(recipient_request.amount.atomic_units)
            .ok_or(KagemushaProofError)?;
        let change_output = match (&local.change_opening, change_amount) {
            (None, 0) => None,
            (Some(opening), amount) if amount != 0 && opening.spend_key != *spend_key => {
                let amount = KagemushaScaledAmountV2::new(amount, first.asset_scale)
                    .map_err(|_| KagemushaProofError)?;
                let note =
                    derive_kagemusha_owned_note_v2(&first.chain_id, &first.asset, amount, opening)?;
                let owner_tag = confidential_v2::derive_confidential_owner_tag_v2_with_diversifier(
                    &opening.spend_key,
                    opening.diversifier,
                )
                .map_err(|_| KagemushaProofError)?;
                outputs.push(ConfidentialTransferOutputV2 {
                    amount: amount.atomic_units,
                    rho: opening.rho,
                    owner_tag,
                });
                Some(note)
            }
            _ => return Err(KagemushaProofError),
        };

        let vk_box = confidential_transfer_v2_vk_box().map_err(|_| KagemushaProofError)?;
        require_kagemusha_confidential_verifier_v2(
            &local.transfer_verifier_id,
            local.transfer_verifier_commitment,
            KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2,
            &vk_box,
        )?;
        let transfer_proof = build_confidential_transfer_proof_v2_with_paths(
            &first.chain_id,
            &asset_id,
            spend_key.as_slice(),
            &input_paths,
            &inputs,
            &outputs,
            first.final_root,
            CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
            &vk_box,
        )
        .map_err(|_| KagemushaProofError)?;
        let (
            input_commitments,
            input_nullifiers,
            output_commitments,
            transfer_root,
            asset_tag,
            chain_tag,
        ) = parse_transfer_public_inputs(&transfer_proof.proof.bytes)
            .map_err(|_| KagemushaProofError)?;
        let transfer_public = KagemushaStepTransferPublicV4 {
            input_commitments,
            input_nullifiers,
            output_commitments,
            root: transfer_root,
            asset_tag,
            chain_tag,
        };
        if transfer_proof.nullifiers
            != split_inputs
                .iter()
                .map(|input| input.input_note.spend_nullifier)
                .collect::<Vec<_>>()
            || transfer_proof.output_commitments
                != std::iter::once(recipient_request.recipient_output.note_commitment)
                    .chain(change_output.as_ref().map(|note| note.note_commitment))
                    .collect::<Vec<_>>()
            || transfer_proof.root != first.final_root
        {
            return Err(KagemushaProofError);
        }
        let mut proof_attachment = ProofAttachment::new_ref(
            ZK_BACKEND_HALO2_IPA.into(),
            transfer_proof.proof,
            local.transfer_verifier_id.clone(),
        );
        proof_attachment.vk_commitment = Some(local.transfer_verifier_commitment);
        let split = KagemushaRecursiveSpendSplitIntentV4 {
            chain_id: first.chain_id.clone(),
            asset: first.asset.clone(),
            inputs: split_inputs,
            topup_anchor_refs: topup_anchor_refs.into_iter().collect(),
            asset_scale: first.asset_scale,
            output_artifact_binding: local.output_artifact_binding.clone(),
            transfer_amount: recipient_request.amount,
            recipient_output: recipient_request.recipient_output.clone(),
            change_output,
            recipient_request_digest: recipient_digest,
            operation_id: local.operation_id,
        };
        split
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let append_request = KagemushaRecursiveSpendAppendRequestV4 {
            previous_inputs: ordered
                .iter()
                .map(|(_, index)| local.previous_inputs[*index].clone())
                .collect(),
            confidential_transfer_proof: proof_attachment,
            split: split.clone(),
            block_height: local.block_height,
        };
        append_request
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let output_membership = local.output_membership.for_append_v4(&split)?;
        let recipient_statement = kagemusha_recursive_spend_append_statement_v4(
            &split,
            KagemushaRecursiveSpendBranchV2::Recipient,
            output_membership.final_root,
            output_membership.dummy_leaf_index,
        )?;
        let recipient_operation = KagemushaStepOperationVectorV4::from_append_v4(
            &split,
            &recipient_statement,
            &transfer_public,
            &output_membership,
        )
        .map_err(|_| KagemushaProofError)?;
        let change_statement = split
            .change_output
            .as_ref()
            .map(|_| {
                kagemusha_recursive_spend_append_statement_v4(
                    &split,
                    KagemushaRecursiveSpendBranchV2::Change,
                    output_membership.final_root,
                    output_membership.dummy_leaf_index,
                )
            })
            .transpose()?;
        let parent_pair_bytes = ordered
            .iter()
            .map(|(_, index)| {
                kagemusha_recursive_spend_pair_bytes_v4(
                    &local.previous_inputs[*index].previous_bundle,
                )
            })
            .collect::<BridgeResult<Vec<_>>>()?;
        {
            let verifier = installed.runtime_verifier()?;
            for (_, index) in &ordered {
                let parent = &local.previous_inputs[*index].previous_bundle;
                verifier
                    .verify_bundle_v4(parent)
                    .map_err(|_| KagemushaProofError)?;
            }
        }
        let prover = installed.runtime_prover()?;
        let recipient_pair = prover
            .prove_append_v4(
                &split,
                &recipient_statement,
                &transfer_public,
                spend_key.as_slice(),
                &input_paths,
                &inputs,
                &outputs,
                &output_membership,
                &parent_pair_bytes,
            )
            .map_err(|_| KagemushaProofError)?;
        let recipient_bundle = build_kagemusha_recursive_spend_bundle_v4(
            installed,
            recipient_statement,
            &recipient_operation,
            recipient_pair,
        )?;
        let recipient_membership_witness = local.output_membership.note_membership_witness(
            local
                .output_membership
                .recipient
                .as_ref()
                .ok_or(KagemushaProofError)?,
        )?;
        recipient_membership_witness
            .validate_for_root(recipient_bundle.statement.final_root)
            .map_err(|_| KagemushaProofError)?;
        let (change_bundle, change_membership_witness, change_operation) =
            match (change_statement, local.output_membership.change.as_ref()) {
                (None, None) => (None, None, None),
                (Some(statement), Some(paths)) => {
                    let operation = KagemushaStepOperationVectorV4::from_append_v4(
                        &split,
                        &statement,
                        &transfer_public,
                        &output_membership,
                    )
                    .map_err(|_| KagemushaProofError)?;
                    let pair = prover
                        .prove_append_v4(
                            &split,
                            &statement,
                            &transfer_public,
                            spend_key.as_slice(),
                            &input_paths,
                            &inputs,
                            &outputs,
                            &output_membership,
                            &parent_pair_bytes,
                        )
                        .map_err(|_| KagemushaProofError)?;
                    let bundle = build_kagemusha_recursive_spend_bundle_v4(
                        installed, statement, &operation, pair,
                    )?;
                    let witness = local.output_membership.note_membership_witness(paths)?;
                    witness
                        .validate_for_root(bundle.statement.final_root)
                        .map_err(|_| KagemushaProofError)?;
                    (Some(bundle), Some(witness), Some(operation))
                }
                _ => return Err(KagemushaProofError),
            };
        // Release the prover before reparsing the smaller terminal-verifier
        // view for output acceptance; the two native sets must never overlap.
        drop(prover);
        let verifier = installed.runtime_verifier()?;
        verifier
            .verify_bundle_operation_v4(&recipient_bundle, &recipient_operation)
            .map_err(|_| KagemushaProofError)?;
        match (&change_bundle, &change_operation) {
            (None, None) => {}
            (Some(bundle), Some(operation)) => verifier
                .verify_bundle_operation_v4(bundle, operation)
                .map_err(|_| KagemushaProofError)?,
            _ => return Err(KagemushaProofError),
        }
        drop(verifier);
        let split_binding_digest = split.binding_digest().map_err(|_| KagemushaProofError)?;
        let change_topup_provenance = change_bundle.as_ref().map(|_| topup_provenance.clone());
        let result = KagemushaRecursiveSpendSplitResultV4 {
            split,
            split_binding_digest,
            recipient_bundle,
            recipient_membership_witness,
            recipient_topup_provenance: topup_provenance,
            change_bundle,
            change_membership_witness,
            change_topup_provenance,
        };
        result
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        Ok(result)
    })();
    recipient_material.amount.zeroize();
    recipient_material.rho.zeroize();
    recipient_material.owner_tag.zeroize();
    result
}

fn execute_kagemusha_recursive_spend_redeem_v4(
    local: &KagemushaRecursiveSpendRedeemLocalRequestV4,
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
) -> BridgeResult<KagemushaRecursiveSpendRedeemBuildResultV4> {
    use iroha_core::zk::{
        ZK_BACKEND_HALO2_IPA,
        confidential_v2::{
            CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID, ConfidentialUnshieldInputV2,
            ConfidentialUnshieldOutputV3, build_confidential_unshield_proof_v3_with_paths,
            confidential_unshield_v3_vk_box, default_confidential_diversifier_v2,
            parse_unshield_public_inputs_v3,
        },
        kagemusha_v2::KagemushaStepOperationVectorV4,
    };
    use offline::{
        KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2, KagemushaRecursiveSpendRedeemBuildRequestV4,
        KagemushaRecursiveSpendRedeemBuildResultV4, KagemushaRecursiveSpendRedeemChangeBranchV4,
        KagemushaRecursiveSpendRedeemUnsignedV4, KagemushaRecursiveSpendRedemptionIntentV4,
        KagemushaUnshieldPublicInputsBindingV2,
    };

    local.validate_shape()?;
    let bundle = &local.bundle;
    validate_kagemusha_topup_provenance_for_bundle_against_installed_v4(
        bundle,
        &local.topup_provenance,
        local.block_height,
        installed,
    )?;
    let statement = &bundle.statement;
    let expected_input = derive_kagemusha_owned_note_v2(
        &statement.chain_id,
        &statement.asset,
        statement.current_note.amount,
        &local.input_opening,
    )?;
    if expected_input != statement.current_note
        || local.input_membership_witness.input_path.root != statement.final_root
        || local.input_membership_witness.dummy_input_path.root != statement.final_root
    // Do not retain the parsed terminal verifier through unshield proving or
    // a recursive change proof; source-backed runtimes reopen it when needed.
    {
        return Err(KagemushaProofError);
    }

    {
        let verifier = installed.runtime_verifier()?;
        verifier
            .verify_bundle_v4(bundle)
            .map_err(|_| KagemushaProofError)?;
    }

    let input_amount = statement.current_note.amount.atomic_units;
    let change_amount = input_amount
        .checked_sub(local.public_amount.atomic_units)
        .ok_or(KagemushaProofError)?;
    let change_output = match (&local.change_opening, change_amount) {
        (None, 0) => None,
        (Some(opening), amount)
            if amount != 0
                && opening.spend_key == local.input_opening.spend_key
                && opening.diversifier == default_confidential_diversifier_v2() =>
        {
            Some(derive_kagemusha_owned_note_v2(
                &statement.chain_id,
                &statement.asset,
                KagemushaScaledAmountV2::new(amount, statement.asset_scale)
                    .map_err(|_| KagemushaProofError)?,
                opening,
            )?)
        }
        _ => return Err(KagemushaProofError),
    };
    let inputs = [ConfidentialUnshieldInputV2 {
        amount: input_amount,
        rho: local.input_opening.rho,
        diversifier: local.input_opening.diversifier,
        leaf_index: usize::try_from(local.input_membership_witness.leaf_index)
            .map_err(|_| KagemushaProofError)?,
    }];
    let input_paths = [
        kagemusha_confidential_privacy_path_v2(&local.input_membership_witness.input_path)?,
        kagemusha_confidential_privacy_path_v2(&local.input_membership_witness.dummy_input_path)?,
    ];
    let outputs = local
        .change_opening
        .as_ref()
        .map_or_else(Vec::new, |opening| {
            vec![ConfidentialUnshieldOutputV3 {
                amount: change_amount,
                rho: opening.rho,
            }]
        });

    // The chain exposes one canonical unshield-v3 verifier record. Its fixed
    // public shape admits either zero private outputs (terminal full
    // redemption) or one private output (partial redemption with change).
    let vk_box = confidential_unshield_v3_vk_box().map_err(|_| KagemushaProofError)?;
    require_kagemusha_confidential_verifier_v2(
        &local.unshield_verifier_id,
        local.unshield_verifier_commitment,
        KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2,
        &vk_box,
    )?;
    let proof = build_confidential_unshield_proof_v3_with_paths(
        &statement.chain_id,
        &statement.asset.to_string(),
        &local.input_opening.spend_key,
        &input_paths,
        &inputs,
        &outputs,
        local.public_amount.atomic_units,
        statement.final_root,
        CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
        &vk_box,
    )
    .map_err(|_| KagemushaProofError)?;
    let (
        input_commitments,
        nullifiers,
        change_output_commitment,
        root,
        public_amount,
        asset_tag,
        chain_tag,
    ) = parse_unshield_public_inputs_v3(&proof.proof.bytes).map_err(|_| KagemushaProofError)?;
    let expected_output_commitments = change_output
        .as_ref()
        .map_or_else(Vec::new, |change| vec![change.note_commitment]);
    if input_commitments != [statement.current_note.note_commitment, [0; 32]]
        || nullifiers != [statement.current_note.spend_nullifier, [0; 32]]
        || proof.nullifiers != vec![statement.current_note.spend_nullifier]
        || proof.output_commitments != expected_output_commitments
        || change_output_commitment
            != change_output
                .as_ref()
                .map_or([0; 32], |change| change.note_commitment)
        || proof.root != statement.final_root
    {
        return Err(KagemushaProofError);
    }
    let proof_box = proof.proof;
    let public_inputs = KagemushaUnshieldPublicInputsBindingV2 {
        input_commitment_0: input_commitments[0],
        input_commitment_1: input_commitments[1],
        nullifier_0: nullifiers[0],
        nullifier_1: nullifiers[1],
        change_output_commitment,
        root,
        public_amount,
        asset_tag,
        chain_tag,
    };
    let public_inputs_digest = public_inputs.digest().map_err(|_| KagemushaProofError)?;
    let parent_bundle_digest = bundle.digest().map_err(|_| KagemushaProofError)?;
    let redemption = KagemushaRecursiveSpendRedemptionIntentV4 {
        chain_id: statement.chain_id.clone(),
        asset: statement.asset.clone(),
        input_note: statement.current_note.clone(),
        parent_branch_claims: statement.branch_claims.clone(),
        parent_topup_anchor_refs: statement.topup_anchor_refs.clone(),
        parent_proof_step_count: statement.proof_step_count,
        parent_peer_hop_count: statement.peer_hop_count,
        parent_bundle_digest,
        input_root: statement.final_root,
        recipient: local.recipient.clone(),
        public_amount: local.public_amount,
        change_output,
        change_artifact_binding: local
            .change_opening
            .as_ref()
            .map(|_| statement.artifact_binding.clone()),
        unshield_public_inputs: public_inputs,
        unshield_public_inputs_digest: public_inputs_digest,
        operation_id: local.operation_id,
    };
    redemption
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    let mut proof_attachment = ProofAttachment::new_ref(
        ZK_BACKEND_HALO2_IPA.into(),
        proof_box,
        local.unshield_verifier_id.clone(),
    );
    proof_attachment.vk_commitment = Some(local.unshield_verifier_commitment);
    let build_request = KagemushaRecursiveSpendRedeemBuildRequestV4 {
        bundle: bundle.clone(),
        recipient: local.recipient.clone(),
        public_amount: local.public_amount,
        unshield_proof: proof_attachment.clone(),
        redemption: redemption.clone(),
        block_height: local.block_height,
        operation_id: local.operation_id,
    };
    build_request
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;

    let (offline_change, offline_change_bundle, offline_change_membership_witness) = match (
        redemption.change_output.as_ref(),
        local.change_output_membership.as_ref(),
    ) {
        (None, None) => (None, None, None),
        (Some(_), Some(paths)) => {
            let output_membership = paths.for_redemption_change_v4(&redemption)?;
            let change_statement = kagemusha_recursive_spend_redemption_change_statement_v4(
                &redemption,
                output_membership.final_root,
                output_membership.dummy_leaf_index,
            )?;
            let change_operation = KagemushaStepOperationVectorV4::from_redemption_change_v4(
                &redemption,
                &change_statement,
                &output_membership,
            )
            .map_err(|_| KagemushaProofError)?;
            let parent_pair = kagemusha_recursive_spend_pair_bytes_v4(bundle)?;
            let pair = {
                let prover = installed.runtime_prover()?;
                prover
                    .prove_redemption_change_v4(
                        &redemption,
                        &change_statement,
                        &local.input_opening.spend_key,
                        &input_paths,
                        &inputs,
                        &outputs,
                        &output_membership,
                        &[parent_pair],
                    )
                    .map_err(|_| KagemushaProofError)?
            };
            let change_bundle = build_kagemusha_recursive_spend_bundle_v4(
                installed,
                change_statement,
                &change_operation,
                pair,
            )?;
            installed
                .runtime_verifier()?
                .verify_bundle_operation_v4(&change_bundle, &change_operation)
                .map_err(|_| KagemushaProofError)?;
            let membership =
                paths.note_membership_witness(paths.change.as_ref().ok_or(KagemushaProofError)?)?;
            membership
                .validate_for_root(change_bundle.statement.final_root)
                .map_err(|_| KagemushaProofError)?;
            let branch = KagemushaRecursiveSpendRedeemChangeBranchV4 {
                output: redemption
                    .change_output
                    .clone()
                    .ok_or(KagemushaProofError)?,
                branch_claims: redemption
                    .change_branch_claims()
                    .map_err(|_| KagemushaProofError)?,
                bundle: change_bundle.clone(),
            };
            branch
                .validate_for_redemption(bundle, &redemption)
                .map_err(|_| KagemushaProofError)?;
            (Some(branch), Some(change_bundle), Some(membership))
        }
        _ => return Err(KagemushaProofError),
    };
    let unsigned = KagemushaRecursiveSpendRedeemUnsignedV4 {
        version: offline::KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        bundle: bundle.clone(),
        recipient: local.recipient.clone(),
        amount: local.public_amount,
        redeem_proof: proof_attachment,
        redemption,
        offline_change,
        block_height: local.block_height,
        operation_id: local.operation_id,
    };
    let authorization_digest = unsigned.digest().map_err(|_| KagemushaProofError)?;
    let offline_change_topup_provenance = offline_change_bundle
        .as_ref()
        .map(|_| local.topup_provenance.clone());
    let result = KagemushaRecursiveSpendRedeemBuildResultV4 {
        unsigned,
        authorization_digest,
        offline_change_bundle,
        offline_change_membership_witness,
        offline_change_topup_provenance,
        operation_id: local.operation_id,
    };
    result
        .validate_for_request(&build_request)
        .map_err(|_| KagemushaProofError)?;
    Ok(result)
}

fn execute_kagemusha_recursive_spend_verify_v4(
    local: &KagemushaRecursiveSpendVerifyLocalRequestV4,
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
) -> BridgeResult<KagemushaRecursiveSpendVerifyResultV4> {
    use offline::{
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4, KagemushaRecursiveSpendVerifyResultV4,
    };

    local.validate_shape()?;
    let request = &local.request;
    request
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    installed
        .verify_topup_roster_binding(&request.topup_provenance.topup_finality_roster_artifact)?;
    for evidence in &request.topup_provenance.topup_finality_evidence {
        installed.verify_topup_finality(
            &evidence.topup_finality_proof,
            &request.topup_provenance.topup_finality_roster_artifact,
            &evidence.topup_anchor,
        )?;
    }
    let verifier = installed.runtime_verifier()?;
    verifier
        .verify_bundle_v4(&request.bundle)
        .map_err(|_| KagemushaProofError)?;
    let summary = request.bundle.summary().map_err(|_| KagemushaProofError)?;
    let result = KagemushaRecursiveSpendVerifyResultV4 {
        valid: true,
        chain_admissible: true,
        lineage_redeemable: true,
        witnessless_redemption_supported: true,
        verifier_key_id: summary.verifier_key_id.clone(),
        verifier_circuit_id: KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4.to_owned(),
        verifier_activation_height: Some(installed.manifest().activation_height),
        verifier_withdraw_height: Some(installed.manifest().withdrawal_height),
        verified_at_block_height: request.block_height,
        verified_at_ms: request.verified_at_ms,
        summary,
        recipient_request_digest: request
            .recipient_request
            .digest()
            .map_err(|_| KagemushaProofError)?,
        request_output_binding_digest: request
            .request_output_binding_digest()
            .map_err(|_| KagemushaProofError)?,
    };
    result
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    Ok(result)
}

#[doc = "Derive a receiver-owned confidential output from public request fields and\na separate canonical local-only note opening.\n\nThe returned Norito archive never contains the spend key or diversifier."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_output_derive_v2(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    receiver_note_opening_ptr: *const c_uchar,
    receiver_note_opening_len: c_ulong,
    out_result_ptr: *mut *mut c_uchar,
    out_result_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_result_ptr, out_result_len)?;
        let request = unsafe {
            read_kagemusha_archive(
                (request_norito_ptr, request_norito_len),
                KAGEMUSHA_PEER_MAX_V2,
            )
        }?;
        let opening = Zeroizing::new(unsafe {
            read_kagemusha_archive(
                (receiver_note_opening_ptr, receiver_note_opening_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?);
        let result = kagemusha_recipient_output_derive_v2(&request, &opening)?;
        let archive = norito::to_bytes(&result).map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_result_ptr, out_result_len, &archive) }
    })())
}

#[doc = "Prepare an exact proof-bound V4 partial-redemption change opening.\n\nBoth input and output use the bridge-local canonical Norito schemas. The\nresult contains secret opening material and must be released only with\n[`connect_norito_kagemusha_secret_free_buffer`]."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_redemption_change_prepare_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_result_ptr: *mut *mut c_uchar,
    out_result_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_result_ptr, out_result_len)?;
        let request_bytes = Zeroizing::new(unsafe {
            read_kagemusha_archive(
                (request_norito_ptr, request_norito_len),
                KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_REQUEST_MAX_BYTES_V4,
            )
        }?);
        let request = decode_canonical_kagemusha_archive::<
            KagemushaRecursiveSpendRedemptionChangePrepareRequestV4,
        >(request_bytes.as_slice())?;
        request.validate()?;
        let preparation = prepare_kagemusha_redemption_change_opening_v4(
            &request.bundle,
            &request.input_opening,
            request.change_amount,
            &request.operation_id,
            &request.entropy,
        )?;
        let archive =
            Zeroizing::new(norito::to_bytes(&preparation).map_err(|_| KagemushaProofError)?);
        require_kagemusha_archive_bound(
            archive.len(),
            KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_RESULT_MAX_BYTES_V4,
        )?;
        unsafe { write_kagemusha_secret_bytes(out_result_ptr, out_result_len, archive.as_slice()) }
    })())
}

#[doc = "Prepare a proof-bound ordinary peer-split change opening from one or two inputs.\n\nThis uses a peer-split-only KDF domain and returns secret-owned opening\nmaterial that must be released with\n[`connect_norito_kagemusha_secret_free_buffer`]."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_peer_split_change_prepare_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_result_ptr: *mut *mut c_uchar,
    out_result_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_result_ptr, out_result_len)?;
        let request_bytes = Zeroizing::new(unsafe {
            read_kagemusha_archive(
                (request_norito_ptr, request_norito_len),
                KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_REQUEST_MAX_BYTES_V4,
            )
        }?);
        let request = decode_canonical_kagemusha_archive::<
            KagemushaRecursiveSpendPeerSplitChangePrepareRequestV4,
        >(request_bytes.as_slice())?;
        if request.version != KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_VERSION_V4 {
            return Err(KagemushaProofError);
        }
        let preparation = prepare_kagemusha_peer_split_change_opening_v4(
            &request.bundles,
            &request.input_openings,
            &request.recipient_request,
            request.change_amount,
            &request.operation_id,
            &request.entropy,
        )?;
        let archive =
            Zeroizing::new(norito::to_bytes(&preparation).map_err(|_| KagemushaProofError)?);
        require_kagemusha_archive_bound(
            archive.len(),
            KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_RESULT_MAX_BYTES_V4,
        )?;
        unsafe { write_kagemusha_secret_bytes(out_result_ptr, out_result_len, archive.as_slice()) }
    })())
}

/// Derive the domain-separated receiver-key reference carried by request and ACK archives.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_receiver_key_reference_v2(
    public_key_ptr: *const c_uchar,
    public_key_len: c_ulong,
    out_reference_ptr: *mut *mut c_uchar,
    out_reference_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_reference_ptr, out_reference_len)?;
        let public_key_bytes =
            unsafe { read_kagemusha_archive((public_key_ptr, public_key_len), 65) }?;
        let public_key = offline::KagemushaDevicePublicKeyV2::from_sec1_bytes(&public_key_bytes)
            .map_err(|_| KagemushaProofError)?;
        let reference = offline::kagemusha_receiver_key_reference_v2(&public_key)
            .map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_reference_ptr, out_reference_len, &reference) }
    })())
}

fn kagemusha_recipient_payment_request_create_v2(
    payload_archive: &[u8],
    signature_bytes: &[u8],
) -> BridgeResult<KagemushaRecipientPaymentRequestV2> {
    let payload = decode_canonical_kagemusha_archive::<
        KagemushaRecipientPaymentRequestSigningPayloadV2,
    >(payload_archive)?;
    let signature = KagemushaDeviceSignatureV2::from_raw_bytes(signature_bytes)
        .map_err(|_| KagemushaProofError)?;
    KagemushaRecipientPaymentRequestV2::from_signed_payload(payload, signature)
        .map_err(|_| KagemushaProofError)
}

fn kagemusha_recipient_payment_request_verify_v2(
    request_archive: &[u8],
    verified_at_ms: u64,
) -> BridgeResult<[u8; 32]> {
    let request =
        decode_canonical_kagemusha_archive::<KagemushaRecipientPaymentRequestV2>(request_archive)?;
    request
        .validate_at(verified_at_ms)
        .map_err(|_| KagemushaProofError)?;
    request.digest().map_err(|_| KagemushaProofError)
}

struct KagemushaVerifiedRecipientRegistrationLineageV2 {
    lineage_archive: Vec<u8>,
    promoted_checkpoint: [u8; 40],
}

struct KagemushaProjectedRecipientReceiveOfferV2 {
    request_archive: Vec<u8>,
    lineage_archive: Vec<u8>,
    publisher_checkpoint_envelope: Vec<u8>,
}

fn kagemusha_recipient_lineage_query_create_v2(
    chain_id: ChainId,
    recipient: AccountId,
    receiver_device_id: String,
    asset: AssetDefinitionId,
    trusted_checkpoint_height: u64,
) -> BridgeResult<Vec<u8>> {
    if trusted_checkpoint_height == 0
        || chain_id.as_str().is_empty()
        || chain_id.as_str().len() > 256
        || chain_id.as_str().trim() != chain_id.as_str()
        || chain_id.as_str().chars().any(char::is_control)
        || receiver_device_id.is_empty()
        || receiver_device_id.len() > 128
        || receiver_device_id.trim() != receiver_device_id
        || receiver_device_id.chars().any(char::is_control)
    {
        return Err(KagemushaProofError);
    }
    norito::to_bytes(&offline_api::OfflineRecipientLineageRequest {
        version: offline_api::OFFLINE_RECIPIENT_LINEAGE_VERSION,
        selector: offline_api::OfflineRecipientLineageSelectorV2 {
            chain_id,
            recipient,
            receiver_device_id,
            asset,
        },
        trusted_checkpoint_height,
    })
    .map_err(|_| KagemushaProofError)
}

fn kagemusha_recipient_registration_lineage_verify_v2(
    request_archive: &[u8],
    lineage_archive: &[u8],
    verified_at_ms: u64,
    trusted_checkpoint_height: u64,
    trusted_checkpoint_context_id: [u8; 32],
) -> BridgeResult<KagemushaVerifiedRecipientRegistrationLineageV2> {
    let request =
        decode_canonical_kagemusha_archive::<KagemushaRecipientPaymentRequestV2>(request_archive)?;
    let lineage = decode_canonical_kagemusha_archive::<
        offline_api::OfflineRecipientRegistrationLineage,
    >(lineage_archive)?;
    let evaluated_context_id = lineage
        .verify_against(
            &request,
            verified_at_ms,
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )
        .map_err(|_| KagemushaProofError)?;
    let mut promoted_checkpoint = [0_u8; 40];
    promoted_checkpoint[..8].copy_from_slice(&lineage.evaluated_block_height.to_be_bytes());
    promoted_checkpoint[8..].copy_from_slice(evaluated_context_id.0.as_ref());
    Ok(KagemushaVerifiedRecipientRegistrationLineageV2 {
        lineage_archive: lineage_archive.to_vec(),
        promoted_checkpoint,
    })
}

fn kagemusha_recipient_receive_offer_create_v2(
    request_archive: &[u8],
    lineage_archive: &[u8],
    publisher_checkpoint_envelope: &[u8],
) -> BridgeResult<Vec<u8>> {
    if publisher_checkpoint_envelope.is_empty()
        || publisher_checkpoint_envelope.len()
            > offline_api::OFFLINE_RECIPIENT_OFFER_MAX_PUBLISHER_ENVELOPE_BYTES
    {
        return Err(KagemushaProofError);
    }
    let request =
        decode_canonical_kagemusha_archive::<KagemushaRecipientPaymentRequestV2>(request_archive)?;
    let lineage = decode_canonical_kagemusha_archive::<
        offline_api::OfflineRecipientRegistrationLineage,
    >(lineage_archive)?;
    let offer = offline_api::OfflineRecipientReceiveOfferV2 {
        version: offline_api::OFFLINE_RECIPIENT_LINEAGE_VERSION,
        request,
        lineage,
        publisher_checkpoint_envelope: Some(publisher_checkpoint_envelope.to_vec()),
    };
    offer
        .validate_structure()
        .map_err(|_| KagemushaProofError)?;
    norito::to_bytes(&offer).map_err(|_| KagemushaProofError)
}

fn kagemusha_recipient_receive_offer_project_v2(
    offer_archive: &[u8],
) -> BridgeResult<KagemushaProjectedRecipientReceiveOfferV2> {
    let offer = decode_canonical_kagemusha_archive::<offline_api::OfflineRecipientReceiveOfferV2>(
        offer_archive,
    )?;
    offer
        .validate_structure()
        .map_err(|_| KagemushaProofError)?;
    let publisher_checkpoint_envelope = offer
        .publisher_checkpoint_envelope()
        .filter(|bytes| !bytes.is_empty())
        .ok_or(KagemushaProofError)?
        .to_vec();
    Ok(KagemushaProjectedRecipientReceiveOfferV2 {
        request_archive: norito::to_bytes(&offer.request).map_err(|_| KagemushaProofError)?,
        lineage_archive: norito::to_bytes(&offer.lineage).map_err(|_| KagemushaProofError)?,
        publisher_checkpoint_envelope,
    })
}

fn kagemusha_recipient_receive_offer_verify_v2(
    offer_archive: &[u8],
    verified_at_ms: u64,
    trusted_checkpoint_height: u64,
    trusted_checkpoint_context_id: [u8; 32],
) -> BridgeResult<(
    KagemushaProjectedRecipientReceiveOfferV2,
    KagemushaVerifiedRecipientRegistrationLineageV2,
)> {
    let projected = kagemusha_recipient_receive_offer_project_v2(offer_archive)?;
    let verified = kagemusha_recipient_registration_lineage_verify_v2(
        &projected.request_archive,
        &projected.lineage_archive,
        verified_at_ms,
        trusted_checkpoint_height,
        trusted_checkpoint_context_id,
    )?;
    Ok((projected, verified))
}

fn kagemusha_request_authorization_preparation_v2(
    preparation_archive: &[u8],
) -> BridgeResult<KagemushaRequestAuthorizationPreparationV2> {
    let preparation = decode_canonical_kagemusha_archive::<
        KagemushaRequestAuthorizationPreparationV2,
    >(preparation_archive)?;
    preparation.validate()?;
    Ok(preparation)
}

fn kagemusha_device_signature_from_strict_der_v2(
    signature_der: &[u8],
) -> BridgeResult<KagemushaDeviceSignatureV2> {
    if !(8..=72).contains(&signature_der.len()) {
        return Err(KagemushaProofError);
    }
    let signature =
        p256::ecdsa::Signature::from_der(signature_der).map_err(|_| KagemushaProofError)?;
    if signature.to_der().as_bytes() != signature_der {
        return Err(KagemushaProofError);
    }
    let signature = signature.normalize_s().unwrap_or(signature);
    KagemushaDeviceSignatureV2::from_raw_bytes(signature.to_bytes().as_slice())
        .map_err(|_| KagemushaProofError)
}

fn kagemusha_read_definite_cbor_header_v1(
    input: &[u8],
    offset: &mut usize,
) -> BridgeResult<(u8, u64)> {
    let first = *input.get(*offset).ok_or(KagemushaProofError)?;
    *offset += 1;
    let major = first >> 5;
    let additional = first & 0x1f;
    let length_bytes = match additional {
        0..=23 => return Ok((major, u64::from(additional))),
        24 => 1,
        25 => 2,
        26 => 4,
        27 => 8,
        _ => return Err(KagemushaProofError),
    };
    let end = offset
        .checked_add(length_bytes)
        .ok_or(KagemushaProofError)?;
    let encoded = input.get(*offset..end).ok_or(KagemushaProofError)?;
    *offset = end;
    let mut value = 0u64;
    for byte in encoded {
        value = (value << 8) | u64::from(*byte);
    }
    Ok((major, value))
}

fn kagemusha_read_definite_cbor_text_v1<'a>(
    input: &'a [u8],
    offset: &mut usize,
) -> BridgeResult<&'a str> {
    let (major, length) = kagemusha_read_definite_cbor_header_v1(input, offset)?;
    if major != 3 || length > 32 {
        return Err(KagemushaProofError);
    }
    let length = usize::try_from(length).map_err(|_| KagemushaProofError)?;
    let end = offset.checked_add(length).ok_or(KagemushaProofError)?;
    let value = input.get(*offset..end).ok_or(KagemushaProofError)?;
    *offset = end;
    core::str::from_utf8(value).map_err(|_| KagemushaProofError)
}

fn kagemusha_read_definite_cbor_bytes_v1(
    input: &[u8],
    offset: &mut usize,
    maximum: usize,
) -> BridgeResult<Vec<u8>> {
    let (major, length) = kagemusha_read_definite_cbor_header_v1(input, offset)?;
    let length = usize::try_from(length).map_err(|_| KagemushaProofError)?;
    if major != 2 || length > maximum {
        return Err(KagemushaProofError);
    }
    let end = offset.checked_add(length).ok_or(KagemushaProofError)?;
    let value = input.get(*offset..end).ok_or(KagemushaProofError)?;
    *offset = end;
    Ok(value.to_vec())
}

fn kagemusha_parse_ios_app_attest_assertion_object_v1(
    assertion_object: &[u8],
) -> BridgeResult<(Vec<u8>, Vec<u8>)> {
    if assertion_object.is_empty()
        || assertion_object.len() > KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_OBJECT_MAX_BYTES_V1
    {
        return Err(KagemushaProofError);
    }
    let mut offset = 0;
    let (major, entries) = kagemusha_read_definite_cbor_header_v1(assertion_object, &mut offset)?;
    if major != 5 || entries != 2 {
        return Err(KagemushaProofError);
    }
    let mut authenticator_data = None;
    let mut signature_der = None;
    for _ in 0..2 {
        match kagemusha_read_definite_cbor_text_v1(assertion_object, &mut offset)? {
            "authenticatorData" if authenticator_data.is_none() => {
                authenticator_data = Some(kagemusha_read_definite_cbor_bytes_v1(
                    assertion_object,
                    &mut offset,
                    offline::KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_AUTH_DATA_MAX_BYTES_V1,
                )?);
            }
            "signature" if signature_der.is_none() => {
                signature_der = Some(kagemusha_read_definite_cbor_bytes_v1(
                    assertion_object,
                    &mut offset,
                    72,
                )?);
            }
            _ => return Err(KagemushaProofError),
        }
    }
    if offset != assertion_object.len() {
        return Err(KagemushaProofError);
    }
    Ok((
        authenticator_data.ok_or(KagemushaProofError)?,
        signature_der.ok_or(KagemushaProofError)?,
    ))
}

fn kagemusha_finalize_hardware_authorization_archive_v2(
    preparation_archive: &[u8],
    authenticator_data: Vec<u8>,
    signature_der: &[u8],
) -> BridgeResult<(Vec<u8>, Vec<u8>)> {
    let preparation = kagemusha_request_authorization_preparation_v2(preparation_archive)?;
    let signature = kagemusha_device_signature_from_strict_der_v2(signature_der)?;
    let authorization = preparation.finalize(authenticator_data, signature)?;
    let archive = norito::to_bytes(&authorization).map_err(|_| KagemushaProofError)?;
    Ok((archive, signature.as_raw_bytes().to_vec()))
}

fn kagemusha_finalize_ios_app_attest_authorization_archive_v2(
    preparation_archive: &[u8],
    assertion_object: &[u8],
) -> BridgeResult<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let (authenticator_data, signature_der) =
        kagemusha_parse_ios_app_attest_assertion_object_v1(assertion_object)?;
    let extracted_authenticator_data = authenticator_data.clone();
    let (archive, signature_raw) = kagemusha_finalize_hardware_authorization_archive_v2(
        preparation_archive,
        authenticator_data,
        &signature_der,
    )?;
    Ok((archive, signature_raw, extracted_authenticator_data))
}

fn kagemusha_receiver_acknowledgement_payload_v2(
    request: &KagemushaRecipientPaymentRequestV2,
    payment: &KagemushaRecursiveSpendPeerPaymentV4,
    accepted_at_ms: u64,
) -> BridgeResult<KagemushaReceiverAcknowledgementPayloadV2> {
    use KagemushaReceiverAcknowledgementPayloadV2;

    request
        .validate_at(accepted_at_ms)
        .map_err(|_| KagemushaProofError)?;
    payment
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    let bundle = &payment.recipient_bundle;
    let request_digest = request.digest().map_err(|_| KagemushaProofError)?;
    let transition = payment
        .recipient_split_transition()
        .map_err(|_| KagemushaProofError)?;
    let operation_id = transition.operation_id;
    let recipient_request_digest = transition.recipient_request_digest;
    if bundle.statement.current_note != request.recipient_output
        || recipient_request_digest != request_digest
    {
        return Err(KagemushaProofError);
    }
    let payload = KagemushaReceiverAcknowledgementPayloadV2 {
        operation_id,
        recipient_request_digest,
        payment_bundle_digest: bundle.digest().map_err(|_| KagemushaProofError)?,
        recipient_commitment: bundle.statement.current_note.note_commitment,
        accepted_at_ms,
        receiver_device_id: request.receiver_device_id.clone(),
        receiver_key_reference: request.recipient_key_reference,
        receiver_public_key: request.receiver_public_key,
    };
    payload
        .validate_public_binding()
        .map_err(|_| KagemushaProofError)?;
    Ok(payload)
}

unsafe fn read_kagemusha_acknowledgement_context_v2(
    request: BridgeBytesInput,
    payment: BridgeBytesInput,
) -> BridgeResult<(Vec<u8>, Vec<u8>)> {
    let request_bytes = unsafe { read_kagemusha_archive(request, KAGEMUSHA_PEER_MAX_V2) }?;
    let payment_bytes = unsafe { read_kagemusha_archive(payment, KAGEMUSHA_PEER_MAX_V4) }?;
    Ok((request_bytes, payment_bytes))
}

/// Return the canonical domain-separated bytes a receiver device signs for a V2 request.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_payment_request_signing_bytes_v2(
    payload_norito_ptr: *const c_uchar,
    payload_norito_len: c_ulong,
    out_signing_bytes_ptr: *mut *mut c_uchar,
    out_signing_bytes_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_signing_bytes_ptr, out_signing_bytes_len)?;
        let bytes = unsafe {
            read_kagemusha_archive(
                (payload_norito_ptr, payload_norito_len),
                KAGEMUSHA_PEER_MAX_V2,
            )
        }?;
        let signing_bytes = kagemusha_recipient_payment_request_signing_bytes_v2(&bytes)?;
        unsafe {
            write_kagemusha_archive_bridge(
                out_signing_bytes_ptr,
                out_signing_bytes_len,
                &signing_bytes,
            )
        }
    })())
}

/// Combine a canonical request payload with an externally produced device signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_payment_request_create_v2(
    payload_norito_ptr: *const c_uchar,
    payload_norito_len: c_ulong,
    signature_ptr: *const c_uchar,
    signature_len: c_ulong,
    out_request_ptr: *mut *mut c_uchar,
    out_request_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_request_ptr, out_request_len)?;
        let payload = unsafe {
            read_kagemusha_archive(
                (payload_norito_ptr, payload_norito_len),
                KAGEMUSHA_PEER_MAX_V2,
            )
        }?;
        let signature = unsafe { read_kagemusha_archive((signature_ptr, signature_len), 128) }?;
        let request = kagemusha_recipient_payment_request_create_v2(&payload, &signature)?;
        let archive = norito::to_bytes(&request).map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_request_ptr, out_request_len, &archive) }
    })())
}

/// Verify a canonical signed request at the caller-provided authoritative time.
///
/// Output is the exact 32-byte request digest bound by the split proof.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_payment_request_verify_v2(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    verified_at_ms: u64,
    out_digest_ptr: *mut *mut c_uchar,
    out_digest_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_digest_ptr, out_digest_len)?;
        let request = unsafe {
            read_kagemusha_archive(
                (request_norito_ptr, request_norito_len),
                KAGEMUSHA_PEER_MAX_V2,
            )
        }?;
        let digest = kagemusha_recipient_payment_request_verify_v2(&request, verified_at_ms)?;
        unsafe { write_kagemusha_archive_bridge(out_digest_ptr, out_digest_len, &digest) }
    })())
}

/// Build a request-independent v2 Torii receiver-lineage selector query.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_lineage_query_create_v2(
    chain_id_ptr: *const c_uchar,
    chain_id_len: c_ulong,
    chain_discriminant: u16,
    recipient_ptr: *const c_uchar,
    recipient_len: c_ulong,
    receiver_device_id_ptr: *const c_uchar,
    receiver_device_id_len: c_ulong,
    asset_ptr: *const c_uchar,
    asset_len: c_ulong,
    trusted_checkpoint_height: u64,
    out_query_ptr: *mut *mut c_uchar,
    out_query_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_query_ptr, out_query_len)?;
        let chain_id = String::from_utf8(unsafe {
            read_kagemusha_archive((chain_id_ptr, chain_id_len), 256)
        }?)
        .map_err(|_| KagemushaProofError)?;
        let recipient = String::from_utf8(unsafe {
            read_kagemusha_archive((recipient_ptr, recipient_len), 1_024)
        }?)
        .map_err(|_| KagemushaProofError)?;
        let receiver_device_id = String::from_utf8(unsafe {
            read_kagemusha_archive((receiver_device_id_ptr, receiver_device_id_len), 128)
        }?)
        .map_err(|_| KagemushaProofError)?;
        let asset =
            String::from_utf8(unsafe { read_kagemusha_archive((asset_ptr, asset_len), 1_024) }?)
                .map_err(|_| KagemushaProofError)?;
        let query = kagemusha_recipient_lineage_query_create_v2(
            chain_id
                .parse::<ChainId>()
                .map_err(|_| KagemushaProofError)?,
            parse_account_id_for_chain(recipient, chain_discriminant)?,
            receiver_device_id,
            parse_asset_definition(asset)?,
            trusted_checkpoint_height,
        )?;
        unsafe { write_kagemusha_archive_bridge(out_query_ptr, out_query_len, &query) }
    })())
}

#[doc = "Verify a v2 receiver-registration lineage against an external trusted checkpoint.\n\nOn success the first output is the byte-identical canonical lineage and the\nsecond is exactly 40 bytes: big-endian evaluated height followed by the\nevaluated `HeightContextId` bytes. Both outputs must be persisted atomically\nby the caller; neither is emitted before all proof checks succeed."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_registration_lineage_verify_v2(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    lineage_norito_ptr: *const c_uchar,
    lineage_norito_len: c_ulong,
    verified_at_ms: u64,
    trusted_checkpoint_height: u64,
    trusted_checkpoint_context_id_ptr: *const c_uchar,
    trusted_checkpoint_context_id_len: c_ulong,
    out_lineage_ptr: *mut *mut c_uchar,
    out_lineage_len: *mut c_ulong,
    out_promoted_checkpoint_ptr: *mut *mut c_uchar,
    out_promoted_checkpoint_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_lineage_ptr, out_lineage_len)?;
        clear_required_output(out_promoted_checkpoint_ptr, out_promoted_checkpoint_len)?;
        let request = unsafe {
            read_kagemusha_archive(
                (request_norito_ptr, request_norito_len),
                KAGEMUSHA_PEER_MAX_V2,
            )
        }?;
        let lineage = unsafe {
            read_kagemusha_archive(
                (lineage_norito_ptr, lineage_norito_len),
                offline_api::OFFLINE_RECIPIENT_LINEAGE_MAX_RESPONSE_BYTES,
            )
        }?;
        let trusted_checkpoint_context_id = unsafe {
            read_fixed_array::<32>(
                trusted_checkpoint_context_id_ptr,
                trusted_checkpoint_context_id_len,
                KagemushaProofError,
            )
        }?;
        let verified = kagemusha_recipient_registration_lineage_verify_v2(
            &request,
            &lineage,
            verified_at_ms,
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )?;
        unsafe {
            write_kagemusha_archive_pair(
                out_lineage_ptr,
                out_lineage_len,
                &verified.lineage_archive,
                out_promoted_checkpoint_ptr,
                out_promoted_checkpoint_len,
                &verified.promoted_checkpoint,
            )
        }
    })())
}

/// Build one canonical direct-peer receiver offer with a non-empty publisher envelope.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_receive_offer_create_v2(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    lineage_norito_ptr: *const c_uchar,
    lineage_norito_len: c_ulong,
    publisher_checkpoint_envelope_ptr: *const c_uchar,
    publisher_checkpoint_envelope_len: c_ulong,
    out_offer_ptr: *mut *mut c_uchar,
    out_offer_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_offer_ptr, out_offer_len)?;
        let request = unsafe {
            read_kagemusha_archive(
                (request_norito_ptr, request_norito_len),
                KAGEMUSHA_PEER_MAX_V2,
            )
        }?;
        let lineage = unsafe {
            read_kagemusha_archive(
                (lineage_norito_ptr, lineage_norito_len),
                offline_api::OFFLINE_RECIPIENT_LINEAGE_MAX_RESPONSE_BYTES,
            )
        }?;
        let publisher_checkpoint_envelope = unsafe {
            read_kagemusha_archive(
                (
                    publisher_checkpoint_envelope_ptr,
                    publisher_checkpoint_envelope_len,
                ),
                offline_api::OFFLINE_RECIPIENT_OFFER_MAX_PUBLISHER_ENVELOPE_BYTES,
            )
        }?;
        let offer = kagemusha_recipient_receive_offer_create_v2(
            &request,
            &lineage,
            &publisher_checkpoint_envelope,
        )?;
        unsafe { write_kagemusha_archive_bridge(out_offer_ptr, out_offer_len, &offer) }
    })())
}

#[doc = "Strictly project one canonical offer for app-owned publisher-envelope verification.\n\nOutputs are the canonical signed request, reusable lineage, and non-empty\nopaque publisher envelope, in that order."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_receive_offer_project_v2(
    offer_norito_ptr: *const c_uchar,
    offer_norito_len: c_ulong,
    out_request_ptr: *mut *mut c_uchar,
    out_request_len: *mut c_ulong,
    out_lineage_ptr: *mut *mut c_uchar,
    out_lineage_len: *mut c_ulong,
    out_publisher_checkpoint_envelope_ptr: *mut *mut c_uchar,
    out_publisher_checkpoint_envelope_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_request_ptr, out_request_len)?;
        clear_required_output(out_lineage_ptr, out_lineage_len)?;
        clear_required_output(
            out_publisher_checkpoint_envelope_ptr,
            out_publisher_checkpoint_envelope_len,
        )?;
        let offer = unsafe {
            read_kagemusha_archive(
                (offer_norito_ptr, offer_norito_len),
                offline_api::OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES,
            )
        }?;
        let projected = kagemusha_recipient_receive_offer_project_v2(&offer)?;
        unsafe {
            write_kagemusha_archive_triple(
                KagemushaArchiveOutput {
                    ptr: out_request_ptr,
                    len: out_request_len,
                    bytes: &projected.request_archive,
                },
                KagemushaArchiveOutput {
                    ptr: out_lineage_ptr,
                    len: out_lineage_len,
                    bytes: &projected.lineage_archive,
                },
                KagemushaArchiveOutput {
                    ptr: out_publisher_checkpoint_envelope_ptr,
                    len: out_publisher_checkpoint_envelope_len,
                    bytes: &projected.publisher_checkpoint_envelope,
                },
            )
        }
    })())
}

#[doc = "Verify the exact whole offer after the app authenticates its projected envelope.\n\nOutputs are the canonical signed request, verified canonical lineage,\npublisher envelope, and promoted checkpoint (`height_be || HeightContextId`)."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recipient_receive_offer_verify_v2(
    offer_norito_ptr: *const c_uchar,
    offer_norito_len: c_ulong,
    verified_at_ms: u64,
    trusted_checkpoint_height: u64,
    trusted_checkpoint_context_id_ptr: *const c_uchar,
    trusted_checkpoint_context_id_len: c_ulong,
    out_request_ptr: *mut *mut c_uchar,
    out_request_len: *mut c_ulong,
    out_lineage_ptr: *mut *mut c_uchar,
    out_lineage_len: *mut c_ulong,
    out_publisher_checkpoint_envelope_ptr: *mut *mut c_uchar,
    out_publisher_checkpoint_envelope_len: *mut c_ulong,
    out_promoted_checkpoint_ptr: *mut *mut c_uchar,
    out_promoted_checkpoint_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_request_ptr, out_request_len)?;
        clear_required_output(out_lineage_ptr, out_lineage_len)?;
        clear_required_output(
            out_publisher_checkpoint_envelope_ptr,
            out_publisher_checkpoint_envelope_len,
        )?;
        clear_required_output(out_promoted_checkpoint_ptr, out_promoted_checkpoint_len)?;
        let offer = unsafe {
            read_kagemusha_archive(
                (offer_norito_ptr, offer_norito_len),
                offline_api::OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES,
            )
        }?;
        let trusted_checkpoint_context_id = unsafe {
            read_fixed_array::<32>(
                trusted_checkpoint_context_id_ptr,
                trusted_checkpoint_context_id_len,
                KagemushaProofError,
            )
        }?;
        let (projected, verified) = kagemusha_recipient_receive_offer_verify_v2(
            &offer,
            verified_at_ms,
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )?;
        unsafe {
            write_kagemusha_archive_quad(
                KagemushaArchiveOutput {
                    ptr: out_request_ptr,
                    len: out_request_len,
                    bytes: &projected.request_archive,
                },
                KagemushaArchiveOutput {
                    ptr: out_lineage_ptr,
                    len: out_lineage_len,
                    bytes: &verified.lineage_archive,
                },
                KagemushaArchiveOutput {
                    ptr: out_publisher_checkpoint_envelope_ptr,
                    len: out_publisher_checkpoint_envelope_len,
                    bytes: &projected.publisher_checkpoint_envelope,
                },
                KagemushaArchiveOutput {
                    ptr: out_promoted_checkpoint_ptr,
                    len: out_promoted_checkpoint_len,
                    bytes: &verified.promoted_checkpoint,
                },
            )
        }
    })())
}

#[doc = "Return the canonical bytes covered by a V2 hardware authorization signature.\n\nThe input is a canonical local-only unsigned preparation. It contains no\nsignature or authenticatorData and cannot decode as a protocol authorization."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_request_authorization_signing_bytes_v2(
    preparation_norito_ptr: *const c_uchar,
    preparation_norito_len: c_ulong,
    out_signing_bytes_ptr: *mut *mut c_uchar,
    out_signing_bytes_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_signing_bytes_ptr, out_signing_bytes_len)?;
        let preparation_bytes = unsafe {
            read_kagemusha_archive(
                (preparation_norito_ptr, preparation_norito_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?;
        let preparation = kagemusha_request_authorization_preparation_v2(&preparation_bytes)?;
        let signing_bytes = preparation.signing_bytes()?;
        unsafe {
            write_kagemusha_archive_bridge(
                out_signing_bytes_ptr,
                out_signing_bytes_len,
                &signing_bytes,
            )
        }
    })())
}

#[doc = "Finalize an unsigned preparation with the exact platform result.\n\nAndroid requires empty authenticatorData. iOS requires the exact authData\nreturned by App Attest. The strict DER signature is normalized to canonical\nlow-S `r || s`; both the protocol archive and those canonical bytes are returned."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_request_authorization_finalize_hardware_v2(
    preparation_norito_ptr: *const c_uchar,
    preparation_norito_len: c_ulong,
    authenticator_data_ptr: *const c_uchar,
    authenticator_data_len: c_ulong,
    signature_der_ptr: *const c_uchar,
    signature_der_len: c_ulong,
    out_authorization_ptr: *mut *mut c_uchar,
    out_authorization_len: *mut c_ulong,
    out_signature_raw_ptr: *mut *mut c_uchar,
    out_signature_raw_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_authorization_ptr, out_authorization_len)?;
        clear_required_output(out_signature_raw_ptr, out_signature_raw_len)?;
        let preparation_bytes = unsafe {
            read_kagemusha_archive(
                (preparation_norito_ptr, preparation_norito_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?;
        let authenticator_data = if authenticator_data_len == 0 {
            Vec::new()
        } else {
            unsafe {
                read_kagemusha_archive(
                    (authenticator_data_ptr, authenticator_data_len),
                    offline::KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_AUTH_DATA_MAX_BYTES_V1,
                )
            }?
        };
        let signature_der =
            unsafe { read_kagemusha_archive((signature_der_ptr, signature_der_len), 72) }?;
        let (archive, signature_raw) = kagemusha_finalize_hardware_authorization_archive_v2(
            &preparation_bytes,
            authenticator_data,
            &signature_der,
        )?;
        unsafe {
            write_kagemusha_archive_pair(
                out_authorization_ptr,
                out_authorization_len,
                &archive,
                out_signature_raw_ptr,
                out_signature_raw_len,
                &signature_raw,
            )
        }
    })())
}

#[doc = "Finalize directly from `DCAppAttestService.generateAssertion` output.\n\nThe assertion object must be one bounded definite two-entry CBOR map with\nexact `authenticatorData` and `signature` byte-string fields. Unknown,\nduplicate, indefinite, trailing, or oversized input fails closed. The\noutputs are the authorization archive, canonical raw-low-S signature, and\nthe exact extracted authenticatorData, atomically."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_request_authorization_finalize_ios_app_attest_v2(
    preparation_norito_ptr: *const c_uchar,
    preparation_norito_len: c_ulong,
    assertion_object_ptr: *const c_uchar,
    assertion_object_len: c_ulong,
    out_authorization_ptr: *mut *mut c_uchar,
    out_authorization_len: *mut c_ulong,
    out_signature_raw_ptr: *mut *mut c_uchar,
    out_signature_raw_len: *mut c_ulong,
    out_authenticator_data_ptr: *mut *mut c_uchar,
    out_authenticator_data_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_bridge_output(out_authorization_ptr, out_authorization_len);
        clear_bridge_output(out_signature_raw_ptr, out_signature_raw_len);
        clear_bridge_output(out_authenticator_data_ptr, out_authenticator_data_len);
        if out_authorization_ptr.is_null()
            || out_authorization_len.is_null()
            || out_signature_raw_ptr.is_null()
            || out_signature_raw_len.is_null()
            || out_authenticator_data_ptr.is_null()
            || out_authenticator_data_len.is_null()
        {
            return Err(NullPointerError);
        }
        let preparation_bytes = unsafe {
            read_kagemusha_archive(
                (preparation_norito_ptr, preparation_norito_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?;
        let assertion_object = unsafe {
            read_kagemusha_archive(
                (assertion_object_ptr, assertion_object_len),
                KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_OBJECT_MAX_BYTES_V1,
            )
        }?;
        let (archive, signature_raw, authenticator_data) =
            kagemusha_finalize_ios_app_attest_authorization_archive_v2(
                &preparation_bytes,
                &assertion_object,
            )?;
        unsafe {
            write_kagemusha_archive_triple(
                KagemushaArchiveOutput {
                    ptr: out_authorization_ptr,
                    len: out_authorization_len,
                    bytes: &archive,
                },
                KagemushaArchiveOutput {
                    ptr: out_signature_raw_ptr,
                    len: out_signature_raw_len,
                    bytes: &signature_raw,
                },
                KagemushaArchiveOutput {
                    ptr: out_authenticator_data_ptr,
                    len: out_authenticator_data_len,
                    bytes: &authenticator_data,
                },
            )
        }
    })())
}

/// Build the canonical ACK payload after request and recipient-bundle verification.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_receiver_acknowledgement_payload_v2(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    peer_payment_norito_ptr: *const c_uchar,
    peer_payment_norito_len: c_ulong,
    accepted_at_ms: u64,
    out_payload_ptr: *mut *mut c_uchar,
    out_payload_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_payload_ptr, out_payload_len)?;
        let (request_bytes, payment_bytes) = unsafe {
            read_kagemusha_acknowledgement_context_v2(
                (request_norito_ptr, request_norito_len),
                (peer_payment_norito_ptr, peer_payment_norito_len),
            )
        }?;
        let request = decode_canonical_kagemusha_archive::<KagemushaRecipientPaymentRequestV2>(
            &request_bytes,
        )?;
        let payment = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendPeerPaymentV4>(
            &payment_bytes,
        )?;
        let payload =
            kagemusha_receiver_acknowledgement_payload_v2(&request, &payment, accepted_at_ms)?;
        let archive = norito::to_bytes(&payload).map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_payload_ptr, out_payload_len, &archive) }
    })())
}

/// Return the canonical domain-separated bytes covered by a receiver ACK signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_receiver_acknowledgement_signing_bytes_v2(
    payload_norito_ptr: *const c_uchar,
    payload_norito_len: c_ulong,
    out_signing_bytes_ptr: *mut *mut c_uchar,
    out_signing_bytes_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_signing_bytes_ptr, out_signing_bytes_len)?;
        let payload_bytes = unsafe {
            read_kagemusha_archive(
                (payload_norito_ptr, payload_norito_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?;
        let payload = decode_canonical_kagemusha_archive::<
            KagemushaReceiverAcknowledgementPayloadV2,
        >(&payload_bytes)?;
        let signing_bytes = payload.signing_bytes().map_err(|_| KagemushaProofError)?;
        unsafe {
            write_kagemusha_archive_bridge(
                out_signing_bytes_ptr,
                out_signing_bytes_len,
                &signing_bytes,
            )
        }
    })())
}

/// Create and fully bind a signed ACK to the original request and recipient bundle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_receiver_acknowledgement_create_v2(
    payload_norito_ptr: *const c_uchar,
    payload_norito_len: c_ulong,
    signature_ptr: *const c_uchar,
    signature_len: c_ulong,
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    peer_payment_norito_ptr: *const c_uchar,
    peer_payment_norito_len: c_ulong,
    out_acknowledgement_ptr: *mut *mut c_uchar,
    out_acknowledgement_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_acknowledgement_ptr, out_acknowledgement_len)?;
        let payload_bytes = unsafe {
            read_kagemusha_archive(
                (payload_norito_ptr, payload_norito_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?;
        let signature = unsafe { read_kagemusha_archive((signature_ptr, signature_len), 128) }?;
        let (request_bytes, payment_bytes) = unsafe {
            read_kagemusha_acknowledgement_context_v2(
                (request_norito_ptr, request_norito_len),
                (peer_payment_norito_ptr, peer_payment_norito_len),
            )
        }?;
        let payload = decode_canonical_kagemusha_archive::<
            KagemushaReceiverAcknowledgementPayloadV2,
        >(&payload_bytes)?;
        let request = decode_canonical_kagemusha_archive::<KagemushaRecipientPaymentRequestV2>(
            &request_bytes,
        )?;
        let payment = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendPeerPaymentV4>(
            &payment_bytes,
        )?;
        payment
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let acknowledgement = KagemushaReceiverAcknowledgementV2 {
            payload,
            signature: KagemushaDeviceSignatureV2::from_raw_bytes(&signature)
                .map_err(|_| KagemushaProofError)?,
        };
        let archive = acknowledgement
            .canonical_archive_for_payment_v4(&request, &payment.recipient_bundle)
            .map_err(|_| KagemushaProofError)?;
        unsafe {
            write_kagemusha_archive_bridge(
                out_acknowledgement_ptr,
                out_acknowledgement_len,
                &archive,
            )
        }
    })())
}

/// Verify the signed ACK, original request, and accepted recipient bundle together.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_receiver_acknowledgement_verify_v2(
    acknowledgement_norito_ptr: *const c_uchar,
    acknowledgement_norito_len: c_ulong,
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    peer_payment_norito_ptr: *const c_uchar,
    peer_payment_norito_len: c_ulong,
    out_result_ptr: *mut *mut c_uchar,
    out_result_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_result_ptr, out_result_len)?;
        let acknowledgement_bytes = unsafe {
            read_kagemusha_archive(
                (acknowledgement_norito_ptr, acknowledgement_norito_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?;
        let (request_bytes, payment_bytes) = unsafe {
            read_kagemusha_acknowledgement_context_v2(
                (request_norito_ptr, request_norito_len),
                (peer_payment_norito_ptr, peer_payment_norito_len),
            )
        }?;
        let acknowledgement = decode_canonical_kagemusha_archive::<
            KagemushaReceiverAcknowledgementV2,
        >(&acknowledgement_bytes)?;
        let request = decode_canonical_kagemusha_archive::<KagemushaRecipientPaymentRequestV2>(
            &request_bytes,
        )?;
        let payment = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendPeerPaymentV4>(
            &payment_bytes,
        )?;
        payment
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let result = acknowledgement
            .verified_result_v4(&request, &payment.recipient_bundle)
            .map_err(|_| KagemushaProofError)?;
        result
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let archive = norito::to_bytes(&result).map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_result_ptr, out_result_len, &archive) }
    })())
}

/// Project a validated local split into the recipient-only peer envelope.
///
/// Sender change never appears in the returned archive.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_peer_payment_from_split_v4(
    split_result_norito_ptr: *const c_uchar,
    split_result_norito_len: c_ulong,
    out_payment_ptr: *mut *mut c_uchar,
    out_payment_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_payment_ptr, out_payment_len)?;
        let split_bytes = unsafe {
            read_kagemusha_archive(
                (split_result_norito_ptr, split_result_norito_len),
                KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4,
            )
        }?;
        let split = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendSplitResultV4>(
            &split_bytes,
        )?;
        let payment = KagemushaRecursiveSpendPeerPaymentV4::from_split_result(&split)
            .map_err(|_| KagemushaProofError)?;
        let archive = norito::to_bytes(&payment).map_err(|_| KagemushaProofError)?;
        require_kagemusha_archive_bound(archive.len(), KAGEMUSHA_PEER_MAX_V4)?;
        unsafe { write_kagemusha_archive_bridge(out_payment_ptr, out_payment_len, &archive) }
    })())
}

#[doc = "Canonically decode and validate a recipient-only peer payment.\n\nReturning the canonical archive makes this a safe gate for SDK typed\ndecoding while keeping the recursive bundle internals opaque."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_peer_payment_validate_v4(
    payment_norito_ptr: *const c_uchar,
    payment_norito_len: c_ulong,
    out_payment_ptr: *mut *mut c_uchar,
    out_payment_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_payment_ptr, out_payment_len)?;
        let payment_bytes = unsafe {
            read_kagemusha_archive(
                (payment_norito_ptr, payment_norito_len),
                KAGEMUSHA_PEER_MAX_V4,
            )
        }?;
        let payment = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendPeerPaymentV4>(
            &payment_bytes,
        )?;
        payment
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let canonical = norito::to_bytes(&payment).map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_payment_ptr, out_payment_len, &canonical) }
    })())
}

/// Decode and validate an opaque ABI-21 bundle, returning its wallet-safe typed summary.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_bundle_summary_v4(
    bundle_norito_ptr: *const c_uchar,
    bundle_norito_len: c_ulong,
    out_summary_ptr: *mut *mut c_uchar,
    out_summary_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_summary_ptr, out_summary_len)?;
        let bundle_bytes = unsafe {
            read_kagemusha_archive(
                (bundle_norito_ptr, bundle_norito_len),
                KAGEMUSHA_PEER_MAX_V4,
            )
        }?;
        let bundle =
            decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendBundleV4>(&bundle_bytes)?;
        bundle
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let summary = bundle.summary().map_err(|_| KagemushaProofError)?;
        let archive = norito::to_bytes(&summary).map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_summary_ptr, out_summary_len, &archive) }
    })())
}

/// Build one canonical, cryptographically validated ABI-21 next-zero frontier.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_output_membership_frontier_build_v4(
    leaf_index: u32,
    flattened_siblings_ptr: *const c_uchar,
    flattened_siblings_len: c_ulong,
    directions_ptr: *const c_uchar,
    directions_len: c_ulong,
    root_ptr: *const c_uchar,
    root_len: c_ulong,
    out_frontier_ptr: *mut *mut c_uchar,
    out_frontier_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_frontier_ptr, out_frontier_len)?;
        let flattened = unsafe {
            read_kagemusha_archive(
                (flattened_siblings_ptr, flattened_siblings_len),
                confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2 * 32,
            )
        }?;
        if flattened.len() != confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2 * 32 {
            return Err(KagemushaProofError);
        }
        let directions = unsafe {
            read_kagemusha_archive(
                (directions_ptr, directions_len),
                confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2,
            )
        }?;
        if directions.len() != confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2 {
            return Err(KagemushaProofError);
        }
        let root = unsafe { read_fixed_array::<32>(root_ptr, root_len, KagemushaProofError) }?;
        let siblings = flattened
            .chunks_exact(32)
            .map(|chunk| <[u8; 32]>::try_from(chunk).map_err(|_| KagemushaProofError))
            .collect::<BridgeResult<Vec<_>>>()?;
        let frontier = KagemushaOutputMembershipFrontierV4 {
            version: KAGEMUSHA_OUTPUT_MEMBERSHIP_FRONTIER_VERSION_V4,
            leaf_index,
            zero_path: KagemushaConfidentialMerklePathV2 {
                siblings,
                directions,
                root,
            },
        };
        frontier.validate()?;
        let archive = norito::to_bytes(&frontier).map_err(|_| KagemushaProofError)?;
        require_kagemusha_archive_bound(archive.len(), KAGEMUSHA_FRONTIER_MAX_V4)?;
        unsafe { write_kagemusha_archive_bridge(out_frontier_ptr, out_frontier_len, &archive) }
    })())
}

/// Derive exact consecutive output paths and the next frontier from authenticated local state.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_output_membership_paths_derive_v4(
    frontier_norito_ptr: *const c_uchar,
    frontier_norito_len: c_ulong,
    recipient_commitment_ptr: *const c_uchar,
    recipient_commitment_len: c_ulong,
    change_commitment_ptr: *const c_uchar,
    change_commitment_len: c_ulong,
    out_paths_ptr: *mut *mut c_uchar,
    out_paths_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_paths_ptr, out_paths_len)?;
        let frontier_bytes = unsafe {
            read_kagemusha_archive(
                (frontier_norito_ptr, frontier_norito_len),
                KAGEMUSHA_FRONTIER_MAX_V4,
            )
        }?;
        let frontier = decode_canonical_kagemusha_archive::<KagemushaOutputMembershipFrontierV4>(
            &frontier_bytes,
        )?;
        frontier.validate()?;
        let optional_commitment =
            |ptr: *const c_uchar, len: c_ulong| -> BridgeResult<Option<[u8; 32]>> {
                if len == 0 {
                    if !ptr.is_null() {
                        return Err(KagemushaProofError);
                    }
                    return Ok(None);
                }
                unsafe { read_fixed_array::<32>(ptr, len, KagemushaProofError) }.map(Some)
            };
        let recipient = optional_commitment(recipient_commitment_ptr, recipient_commitment_len)?;
        let change = optional_commitment(change_commitment_ptr, change_commitment_len)?;
        let paths =
            kagemusha_output_membership_paths_from_frontier_v4(&frontier, recipient, change)?;
        let archive = norito::to_bytes(&paths).map_err(|_| KagemushaProofError)?;
        require_kagemusha_archive_bound(archive.len(), KAGEMUSHA_PATHS_MAX_V4)?;
        unsafe { write_kagemusha_archive_bridge(out_paths_ptr, out_paths_len, &archive) }
    })())
}

/// Validate one persisted spendable branch and return its proof-bound next-zero frontier.
fn validate_kagemusha_recursive_spend_branch_against_installed_v4(
    bundle: &KagemushaRecursiveSpendBundleV4,
    provenance: &KagemushaRecursiveSpendTopUpProvenanceV4,
    witness: &KagemushaNoteMembershipWitnessV2,
    opening: &KagemushaNoteOpeningV2,
    block_height: u64,
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
) -> BridgeResult<KagemushaOutputMembershipFrontierV4> {
    opening.validate()?;
    let statement = &bundle.statement;
    let expected_note = derive_kagemusha_owned_note_v2(
        &statement.chain_id,
        &statement.asset,
        statement.current_note.amount,
        opening,
    )?;
    if expected_note != statement.current_note {
        return Err(KagemushaProofError);
    }
    validate_kagemusha_topup_provenance_for_bundle_against_installed_v4(
        bundle,
        provenance,
        block_height,
        installed,
    )?;
    let verifier = installed.runtime_verifier()?;
    verifier
        .verify_bundle_v4(bundle)
        .map_err(|_| KagemushaProofError)?;
    kagemusha_output_membership_frontier_from_witness_v4(bundle, witness)
}

/// Validate one persisted spendable branch and return its proof-bound next-zero frontier.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_branch_validate_v4(
    bundle_norito_ptr: *const c_uchar,
    bundle_norito_len: c_ulong,
    provenance_norito_ptr: *const c_uchar,
    provenance_norito_len: c_ulong,
    witness_norito_ptr: *const c_uchar,
    witness_norito_len: c_ulong,
    opening_norito_ptr: *const c_uchar,
    opening_norito_len: c_ulong,
    block_height: u64,
    out_frontier_ptr: *mut *mut c_uchar,
    out_frontier_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_frontier_ptr, out_frontier_len)?;
        let _permit = try_acquire_kagemusha_heavy_proof_permit_v4()?;
        let bundle_bytes = unsafe {
            read_kagemusha_archive_bytes_bounded(
                bundle_norito_ptr,
                bundle_norito_len,
                KAGEMUSHA_PEER_MAX_V4,
            )
        }?;
        let provenance_bytes = unsafe {
            read_kagemusha_archive_bytes_bounded(
                provenance_norito_ptr,
                provenance_norito_len,
                KAGEMUSHA_PROVENANCE_MAX_V4,
            )
        }?;
        let witness_bytes = Zeroizing::new(unsafe {
            read_kagemusha_archive_bytes_bounded(
                witness_norito_ptr,
                witness_norito_len,
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?);
        let opening_bytes = Zeroizing::new(unsafe {
            read_kagemusha_archive_bytes_bounded(
                opening_norito_ptr,
                opening_norito_len,
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?);
        let bundle =
            decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendBundleV4>(&bundle_bytes)?;
        let provenance = decode_canonical_kagemusha_archive::<
            KagemushaRecursiveSpendTopUpProvenanceV4,
        >(&provenance_bytes)?;
        let mut witness = decode_canonical_kagemusha_sensitive_archive::<
            KagemushaNoteMembershipWitnessV2,
        >(&witness_bytes)?;
        let frontier_result = (|| {
            let opening = decode_canonical_kagemusha_sensitive_archive::<KagemushaNoteOpeningV2>(
                &opening_bytes,
            )?;
            let installed = require_kagemusha_recursive_spend_artifact_binding_v4(
                &bundle.statement.artifact_binding,
            )?;
            validate_kagemusha_recursive_spend_branch_against_installed_v4(
                &bundle,
                &provenance,
                &witness,
                &opening,
                block_height,
                installed.as_ref(),
            )
        })();
        zeroize_kagemusha_note_membership_witness_v2(&mut witness);
        let frontier = frontier_result?;
        let archive = norito::to_bytes(&frontier).map_err(|_| KagemushaProofError)?;
        require_kagemusha_archive_bound(archive.len(), KAGEMUSHA_FRONTIER_MAX_V4)?;
        unsafe { write_kagemusha_archive_bridge(out_frontier_ptr, out_frontier_len, &archive) }
    })())
}

#[doc = "Build and fully verify the canonical provenance for a first-origin ABI-21 bundle.\n\nThis boundary intentionally accepts one anchor/proof pair: a freshly initialized\nbranch has exactly one top-up origin. Merged provenance is produced only by the\nrecursive append path from its one or two already authenticated parents."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_topup_provenance_build_v4(
    bundle_norito_ptr: *const c_uchar,
    bundle_norito_len: c_ulong,
    roster_norito_ptr: *const c_uchar,
    roster_norito_len: c_ulong,
    anchor_norito_ptr: *const c_uchar,
    anchor_norito_len: c_ulong,
    finality_proof_norito_ptr: *const c_uchar,
    finality_proof_norito_len: c_ulong,
    block_height: u64,
    out_provenance_ptr: *mut *mut c_uchar,
    out_provenance_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_provenance_ptr, out_provenance_len)?;
        let bundle_bytes = unsafe {
            read_kagemusha_archive(
                (bundle_norito_ptr, bundle_norito_len),
                KAGEMUSHA_PEER_MAX_V4,
            )
        }?;
        let roster_bytes = unsafe {
            read_kagemusha_archive(
                (roster_norito_ptr, roster_norito_len),
                KAGEMUSHA_ROSTER_MAX_V2 as usize,
            )
        }?;
        let anchor_bytes = unsafe {
            read_kagemusha_archive(
                (anchor_norito_ptr, anchor_norito_len),
                KAGEMUSHA_ANCHOR_MAX_V2 as usize,
            )
        }?;
        let proof_bytes = unsafe {
            read_kagemusha_archive(
                (finality_proof_norito_ptr, finality_proof_norito_len),
                KAGEMUSHA_FINALITY_PROOF_MAX_V2 as usize,
            )
        }?;
        let bundle =
            decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendBundleV4>(&bundle_bytes)?;
        let roster = decode_canonical_kagemusha_archive::<KagemushaTopUpFinalityRosterArtifactV2>(
            &roster_bytes,
        )?;
        let anchor = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendTopUpAnchorV4>(
            &anchor_bytes,
        )?;
        let finality_proof =
            decode_canonical_kagemusha_archive::<KagemushaTopUpFinalityProofV2>(&proof_bytes)?;
        let provenance = KagemushaRecursiveSpendTopUpProvenanceV4 {
            topup_finality_roster_artifact: roster,
            topup_finality_evidence: vec![KagemushaRecursiveSpendTopUpFinalityEvidenceV4 {
                topup_anchor: anchor,
                topup_finality_proof: finality_proof,
            }],
        };
        validate_kagemusha_topup_provenance_for_bundle_v4(&bundle, &provenance, block_height)?;
        let archive = norito::to_bytes(&provenance).map_err(|_| KagemushaProofError)?;
        require_kagemusha_archive_bound(archive.len(), KAGEMUSHA_PROVENANCE_MAX_V4)?;
        unsafe { write_kagemusha_archive_bridge(out_provenance_ptr, out_provenance_len, &archive) }
    })())
}

/// Canonically decode and fully verify provenance for one ABI-21 bundle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_topup_provenance_validate_v4(
    bundle_norito_ptr: *const c_uchar,
    bundle_norito_len: c_ulong,
    provenance_norito_ptr: *const c_uchar,
    provenance_norito_len: c_ulong,
    block_height: u64,
    out_provenance_ptr: *mut *mut c_uchar,
    out_provenance_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_provenance_ptr, out_provenance_len)?;
        let bundle_bytes = unsafe {
            read_kagemusha_archive(
                (bundle_norito_ptr, bundle_norito_len),
                KAGEMUSHA_PEER_MAX_V4,
            )
        }?;
        let provenance_bytes = unsafe {
            read_kagemusha_archive(
                (provenance_norito_ptr, provenance_norito_len),
                KAGEMUSHA_PROVENANCE_MAX_V4,
            )
        }?;
        let bundle =
            decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendBundleV4>(&bundle_bytes)?;
        let provenance = decode_canonical_kagemusha_archive::<
            KagemushaRecursiveSpendTopUpProvenanceV4,
        >(&provenance_bytes)?;
        validate_kagemusha_topup_provenance_for_bundle_v4(&bundle, &provenance, block_height)?;
        let archive = norito::to_bytes(&provenance).map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_provenance_ptr, out_provenance_len, &archive) }
    })())
}

#[doc = "Return the exact ABI-21/V4 recursive-spend capability contract.\n\nSymbol presence is not a readiness signal. Availability requires one live\neight-role source whose authenticated release was fully qualified at install."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_capabilities_v4(
    out_capabilities_ptr: *mut *mut c_uchar,
    out_capabilities_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_capabilities_ptr, out_capabilities_len)?;
        let installed = kagemusha_recursive_spend_installed_artifact_set_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?
            .clone();
        let (max_proof_bytes, proof_backend_available, missing_gates) = match (
            offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE,
            installed,
        ) {
            (true, Some(installed)) => {
                installed.validate_live_inventory()?;
                (installed.manifest().max_proof_bytes, true, Vec::new())
            }
            (true, None) => (
                offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_PAIR_ABSOLUTE_MAX_BYTES_V4,
                false,
                vec!["authenticated-v4-artifact-installation".to_owned()],
            ),
            (false, _) => (
                offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_PAIR_ABSOLUTE_MAX_BYTES_V4,
                false,
                vec!["authenticated-production-promotion".to_owned()],
            ),
        };
        let capabilities = offline::KagemushaRecursiveSpendNativeCapabilitiesV4 {
            bridge_abi_version: offline::KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
            artifact_manifest_schema:
                offline::KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MANIFEST_SCHEMA_V4.to_owned(),
            proof_backend: offline::KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4.to_owned(),
            transcript_profile: offline::KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_TRANSCRIPT_V4
                .to_owned(),
            proof_envelope_version:
                offline::KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_PROOF_ENVELOPE_VERSION_V4,
            step_eq_circuit_id: offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4.to_owned(),
            step_ep_circuit_id: offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4.to_owned(),
            artifact_roles: offline::KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_ROLES_V4
                .map(str::to_owned)
                .to_vec(),
            max_proof_bytes,
            proof_backend_available,
            missing_gates,
        };
        capabilities
            .validate()
            .map_err(|_| KagemushaUnavailableError)?;
        let archive = norito::to_bytes(&capabilities).map_err(|_| KagemushaUnavailableError)?;
        unsafe {
            write_kagemusha_archive_bridge(out_capabilities_ptr, out_capabilities_len, &archive)
        }
    })())
}

/// Bind stable roster bytes to the separate ABI-21 roster reference without
/// reinterpreting the V4 manifest as an ABI-19 release.
fn verify_kagemusha_topup_roster_binding_v4(
    roster: &KagemushaTopUpFinalityRosterArtifactV2,
    manifest: &KagemushaRecursiveSpendArtifactManifestV4,
) -> BridgeResult<()> {
    roster
        .validate_structure()
        .map_err(|_| KagemushaProofError)?;
    manifest.validate().map_err(|_| KagemushaProofError)?;
    let descriptor = &manifest.topup_finality_roster_artifact;
    descriptor.validate().map_err(|_| KagemushaProofError)?;
    let roster_bytes = norito::to_bytes(roster).map_err(|_| KagemushaProofError)?;
    if roster.chain_id != manifest.chain_id
        || roster.artifact_generation != manifest.generation
        || descriptor.artifact_generation != manifest.generation
        || descriptor.size_bytes
            != u64::try_from(roster_bytes.len()).map_err(|_| KagemushaProofError)?
        || descriptor.sha256 != <[u8; 32]>::from(Sha256::digest(&roster_bytes))
    {
        return Err(KagemushaProofError);
    }
    Ok(())
}

fn verify_kagemusha_topup_finality_against_manifest_v4(
    proof: &KagemushaTopUpFinalityProofV2,
    roster: &KagemushaTopUpFinalityRosterArtifactV2,
    anchor: &KagemushaRecursiveSpendTopUpAnchorV4,
    manifest: &KagemushaRecursiveSpendArtifactManifestV4,
    expected_manifest_sha256: [u8; 32],
) -> BridgeResult<()> {
    manifest.validate().map_err(|_| KagemushaProofError)?;
    let manifest_bytes = norito::to_bytes(manifest).map_err(|_| KagemushaProofError)?;
    if expected_manifest_sha256 == [0; 32]
        || <[u8; 32]>::from(Sha256::digest(&manifest_bytes)) != expected_manifest_sha256
    {
        return Err(KagemushaProofError);
    }
    let installed = require_kagemusha_recursive_spend_installed_artifact_set_v4()?;
    if installed.manifest_sha256 != expected_manifest_sha256 || installed.manifest() != manifest {
        return Err(KagemushaArtifactError);
    }
    verify_kagemusha_topup_roster_binding_v4(roster, manifest)?;
    kagemusha_finality::verify_kagemusha_topup_finality_v4(
        proof,
        roster,
        anchor,
        manifest,
        expected_manifest_sha256,
    )
    .map(|_| ())
    .map_err(|_| KagemushaProofError)
}

/// Verify one complete branch provenance inventory against the exact installed release.
fn verify_kagemusha_topup_provenance_against_installed_v4(
    provenance: &KagemushaRecursiveSpendTopUpProvenanceV4,
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
) -> BridgeResult<()> {
    installed.verify_topup_roster_binding(&provenance.topup_finality_roster_artifact)?;
    for evidence in &provenance.topup_finality_evidence {
        installed.verify_topup_finality(
            &evidence.topup_finality_proof,
            &provenance.topup_finality_roster_artifact,
            &evidence.topup_anchor,
        )?;
    }
    Ok(())
}

/// Validate one branch provenance inventory against an already selected,
/// mode-safe artifact set. Candidate-lab callers must not re-enter the
/// production registry while executing the shared ABI-21 lifecycle.
fn validate_kagemusha_topup_provenance_for_bundle_against_installed_v4(
    bundle: &KagemushaRecursiveSpendBundleV4,
    provenance: &KagemushaRecursiveSpendTopUpProvenanceV4,
    block_height: u64,
    installed: &(dyn KagemushaRecursiveSpendArtifactSetViewV4 + Send + Sync),
) -> BridgeResult<()> {
    validate_kagemusha_bundle_shape_v4(bundle)?;
    provenance
        .validate_for_bundle_at(bundle, block_height)
        .map_err(|_| KagemushaProofError)?;
    validate_kagemusha_recursive_spend_release_context_v4(
        installed,
        &bundle.statement.chain_id,
        &bundle.statement.asset,
        bundle.statement.asset_scale,
        block_height,
        false,
    )?;
    verify_kagemusha_topup_provenance_against_installed_v4(provenance, installed)
}

fn validate_kagemusha_topup_provenance_for_bundle_v4(
    bundle: &KagemushaRecursiveSpendBundleV4,
    provenance: &KagemushaRecursiveSpendTopUpProvenanceV4,
    block_height: u64,
) -> BridgeResult<()> {
    let installed =
        require_kagemusha_recursive_spend_artifact_binding_v4(&bundle.statement.artifact_binding)?;
    validate_kagemusha_topup_provenance_for_bundle_against_installed_v4(
        bundle,
        provenance,
        block_height,
        installed.as_ref(),
    )
}

#[doc = "Verify one compact Kagemusha top-up finality proof against a complete\nchain-issued anchor and a pre-fetched, content-addressed validator roster\nartifact.\n\nThe proof, roster, anchor, and V4 manifest must be canonical Norito\narchives. The manifest digest is pinned first, then native code selects the\nexact roster descriptor from that typed manifest and binds the anchor's\nchain, asset, scale, generation, height, and canonical digest; a parallel\nJSON field or generation label is never accepted as a trust anchor."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_topup_finality_verify_v4(
    proof_norito_ptr: *const c_uchar,
    proof_norito_len: c_ulong,
    roster_norito_ptr: *const c_uchar,
    roster_norito_len: c_ulong,
    anchor_norito_ptr: *const c_uchar,
    anchor_norito_len: c_ulong,
    manifest_norito_ptr: *const c_uchar,
    manifest_norito_len: c_ulong,
    expected_manifest_sha256_ptr: *const c_uchar,
    expected_manifest_sha256_len: c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        if proof_norito_ptr.is_null()
            || roster_norito_ptr.is_null()
            || anchor_norito_ptr.is_null()
            || manifest_norito_ptr.is_null()
            || expected_manifest_sha256_ptr.is_null()
        {
            return Err(NullPointerError);
        }
        let proof_len = usize::try_from(proof_norito_len).map_err(|_| KagemushaProofError)?;
        let roster_len = usize::try_from(roster_norito_len).map_err(|_| KagemushaProofError)?;
        let anchor_len = usize::try_from(anchor_norito_len).map_err(|_| KagemushaProofError)?;
        if proof_len == 0
            || u64::try_from(proof_len)
                .map_or(true, |length| length > KAGEMUSHA_FINALITY_PROOF_MAX_V2)
            || roster_len == 0
            || u64::try_from(roster_len).map_or(true, |length| length > KAGEMUSHA_ROSTER_MAX_V2)
            || anchor_len == 0
            || u64::try_from(anchor_len).map_or(true, |length| length > KAGEMUSHA_ANCHOR_MAX_V2)
            || manifest_norito_len == 0
            || manifest_norito_len > KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4
            || expected_manifest_sha256_len != 32
        {
            return Err(KagemushaProofError);
        }
        let proof_bytes = unsafe {
            read_kagemusha_archive(
                (proof_norito_ptr, proof_norito_len),
                KAGEMUSHA_FINALITY_PROOF_MAX_V2 as usize,
            )
        }?;
        let roster_bytes = unsafe {
            read_kagemusha_archive(
                (roster_norito_ptr, roster_norito_len),
                KAGEMUSHA_ROSTER_MAX_V2 as usize,
            )
        }?;
        let anchor_bytes = unsafe {
            read_kagemusha_archive(
                (anchor_norito_ptr, anchor_norito_len),
                KAGEMUSHA_ANCHOR_MAX_V2 as usize,
            )
        }?;
        let manifest_bytes = unsafe {
            read_kagemusha_archive(
                (manifest_norito_ptr, manifest_norito_len),
                KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4 as usize,
            )
        }?;
        let expected_manifest_sha256 = unsafe {
            read_kagemusha_digest(
                (expected_manifest_sha256_ptr, expected_manifest_sha256_len),
                KagemushaProofError,
            )
        }?;
        let manifest = decode_canonical_kagemusha_archive::<
            KagemushaRecursiveSpendArtifactManifestV4,
        >(&manifest_bytes)
        .map_err(|_| KagemushaProofError)?;
        let roster_descriptor = &manifest.topup_finality_roster_artifact;
        let expected_roster_sha256 = roster_descriptor.sha256;
        if expected_roster_sha256 == [0; 32]
            || roster_descriptor.size_bytes != u64::try_from(roster_len).unwrap_or(u64::MAX)
            || <[u8; 32]>::from(Sha256::digest(&roster_bytes)) != expected_roster_sha256
        {
            // The trusted typed manifest, rather than the parallel JSON
            // projection, is the sole authority for roster bytes.
            return Err(KagemushaProofError);
        }
        let proof: KagemushaTopUpFinalityProofV2 =
            decode_canonical_kagemusha_archive(&proof_bytes)?;
        let roster: KagemushaTopUpFinalityRosterArtifactV2 =
            decode_canonical_kagemusha_archive(&roster_bytes)?;
        let anchor: KagemushaRecursiveSpendTopUpAnchorV4 =
            decode_canonical_kagemusha_archive(&anchor_bytes)?;
        verify_kagemusha_topup_finality_against_manifest_v4(
            &proof,
            &roster,
            &anchor,
            &manifest,
            expected_manifest_sha256,
        )
    })())
}

fn decode_kagemusha_recursive_spend_manifest_v4(
    manifest_norito_ptr: *const c_uchar,
    manifest_norito_len: c_ulong,
    expected_manifest_sha256_ptr: *const c_uchar,
    expected_manifest_sha256_len: c_ulong,
) -> BridgeResult<(KagemushaRecursiveSpendArtifactManifestV4, [u8; 32])> {
    if manifest_norito_ptr.is_null() || expected_manifest_sha256_ptr.is_null() {
        return Err(NullPointerError);
    }
    if manifest_norito_len == 0
        || manifest_norito_len > KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4
        || expected_manifest_sha256_len != 32
    {
        return Err(KagemushaArtifactError);
    }
    let manifest_bytes = unsafe {
        read_kagemusha_archive(
            (manifest_norito_ptr, manifest_norito_len),
            KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4 as usize,
        )
    }?;
    let expected_manifest_sha256 = unsafe {
        read_kagemusha_digest(
            (expected_manifest_sha256_ptr, expected_manifest_sha256_len),
            KagemushaArtifactError,
        )
    }?;
    if expected_manifest_sha256 == [0; 32]
        || <[u8; 32]>::from(Sha256::digest(&manifest_bytes)) != expected_manifest_sha256
    {
        return Err(KagemushaArtifactError);
    }
    let manifest = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendArtifactManifestV4>(
        &manifest_bytes,
    )
    .map_err(|_| KagemushaArtifactError)?;
    manifest.validate().map_err(|_| KagemushaArtifactError)?;
    Ok((manifest, expected_manifest_sha256))
}

#[doc = "Begin bounded streaming of one complete, manifest-bound ABI-21 package.\n\nThe caller supplies an opaque `KRV4KEY` file. The canonical manifest and\none unique framed-file digest are pinned before allocating an anonymous\ncreate-new private spool and a V4-namespaced handle."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_artifact_begin_v4(
    manifest_norito_ptr: *const c_uchar,
    manifest_norito_len: c_ulong,
    expected_manifest_sha256_ptr: *const c_uchar,
    expected_manifest_sha256_len: c_ulong,
    expected_artifact_sha256_ptr: *const c_uchar,
    expected_artifact_sha256_len: c_ulong,
    out_handle: *mut u64,
) -> c_int {
    if !out_handle.is_null() {
        unsafe { *out_handle = 0 };
    }
    bridge_result_to_code((|| {
        require_kagemusha_recursive_spend_production_promotion_v4()?;
        if out_handle.is_null() || expected_artifact_sha256_ptr.is_null() {
            return Err(NullPointerError);
        }
        if expected_artifact_sha256_len != 32 {
            return Err(KagemushaArtifactError);
        }
        let (manifest, expected_manifest_sha256) = decode_kagemusha_recursive_spend_manifest_v4(
            manifest_norito_ptr,
            manifest_norito_len,
            expected_manifest_sha256_ptr,
            expected_manifest_sha256_len,
        )?;
        let expected_artifact_sha256 = unsafe {
            read_kagemusha_digest(
                (expected_artifact_sha256_ptr, expected_artifact_sha256_len),
                KagemushaArtifactError,
            )
        }?;
        let mut matches = manifest
            .profiles
            .iter()
            .flat_map(|profile| profile.artifacts.iter())
            .filter(|artifact| artifact.sha256 == expected_artifact_sha256);
        let descriptor = matches.next().cloned().ok_or(KagemushaArtifactError)?;
        if expected_artifact_sha256 == [0; 32] || matches.next().is_some() {
            return Err(KagemushaArtifactError);
        }

        let mut registry = kagemusha_recursive_spend_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?;
        if registry.len() >= KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_SESSIONS_V4 {
            return Err(KagemushaArtifactError);
        }
        let mut declared_bytes = descriptor.size_bytes;
        for active in registry.values() {
            let active = active.lock().map_err(|_| KagemushaArtifactError)?;
            if active.state.descriptor.sha256 == descriptor.sha256 {
                return Err(KagemushaArtifactError);
            }
            declared_bytes = declared_bytes
                .checked_add(active.state.descriptor.size_bytes)
                .ok_or(KagemushaArtifactError)?;
        }
        if declared_bytes > KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_DECLARED_BYTES_V4 {
            return Err(KagemushaArtifactError);
        }

        let mut handle = None;
        for _ in 0..32 {
            let counter = KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLES_V4
                .fetch_add(1, Ordering::Relaxed)
                & KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_COUNTER_MASK_V4;
            if counter == 0 {
                continue;
            }
            let candidate = KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_NAMESPACE_V4 | counter;
            if !registry.contains_key(&candidate) {
                handle = Some(candidate);
                break;
            }
        }
        let handle = handle.ok_or(KagemushaArtifactError)?;
        let (file, retained_read_only, staging_path) =
            open_kagemusha_recursive_spend_artifact_v4()?;
        let artifact = Arc::new(Mutex::new(KagemushaRecursiveSpendArtifactIngestV4 {
            manifest,
            manifest_sha256: expected_manifest_sha256,
            state: KagemushaArtifactIngestStateV4 {
                descriptor,
                file: Some(file),
                framed_sha256: Sha256::new(),
                written: 0,
                ready: false,
                failed: false,
            },
            retained_read_only,
            staging_path,
            sealed_read_only: false,
        }));
        registry.insert(handle, artifact);
        unsafe { *out_handle = handle };
        Ok(())
    })())
}

unsafe fn append_kagemusha_artifact_chunk_v4(
    artifact: &mut KagemushaArtifactIngestStateV4,
    chunk_ptr: *const c_uchar,
    chunk_len: c_ulong,
) -> BridgeResult<()> {
    if chunk_ptr.is_null() || chunk_len == 0 || artifact.ready || artifact.failed {
        return Err(KagemushaArtifactError);
    }
    let chunk_len = usize::try_from(chunk_len).map_err(|_| KagemushaArtifactError)?;
    if chunk_len > KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_CHUNK_BYTES_V4 {
        return Err(KagemushaArtifactError);
    }
    let next = artifact
        .written
        .checked_add(u64::try_from(chunk_len).map_err(|_| KagemushaArtifactError)?)
        .filter(|next| *next <= artifact.descriptor.size_bytes)
        .ok_or(KagemushaArtifactError)?;
    let chunk = unsafe { slice::from_raw_parts(chunk_ptr, chunk_len) };
    if artifact
        .file
        .as_mut()
        .ok_or(KagemushaArtifactError)?
        .write_all(chunk)
        .is_err()
    {
        artifact.failed = true;
        return Err(KagemushaArtifactError);
    }
    artifact.framed_sha256.update(chunk);
    artifact.written = next;
    Ok(())
}

/// Append one package chunk directly to its held private V4 spool.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_artifact_write_v4(
    handle: u64,
    chunk_ptr: *const c_uchar,
    chunk_len: c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        require_kagemusha_recursive_spend_production_promotion_v4()?;
        if !is_kagemusha_recursive_spend_artifact_handle_v4(handle) {
            return Err(KagemushaArtifactError);
        }
        let artifact = kagemusha_recursive_spend_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?
            .get(&handle)
            .cloned()
            .ok_or(KagemushaArtifactError)?;
        let mut artifact = artifact.lock().map_err(|_| KagemushaArtifactError)?;
        if artifact.sealed_read_only {
            return Err(KagemushaArtifactError);
        }
        unsafe { append_kagemusha_artifact_chunk_v4(&mut artifact.state, chunk_ptr, chunk_len) }
    })())
}

/// Finalize only after the held file re-parses and all framed/header/payload
/// identities match its pinned V4 descriptor.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_kagemusha_recursive_spend_artifact_finalize_v4(
    handle: u64,
) -> c_int {
    bridge_result_to_code((|| {
        let _permit = try_acquire_kagemusha_heavy_proof_permit_v4()?;
        require_kagemusha_recursive_spend_production_promotion_v4()?;
        if !is_kagemusha_recursive_spend_artifact_handle_v4(handle) {
            return Err(KagemushaArtifactError);
        }
        let artifact = kagemusha_recursive_spend_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?
            .get(&handle)
            .cloned()
            .ok_or(KagemushaArtifactError)?;
        let mut artifact_guard = artifact.lock().map_err(|_| KagemushaArtifactError)?;
        if artifact_guard.ready || artifact_guard.failed {
            return Err(KagemushaArtifactError);
        }
        let streamed_digest: [u8; 32] = artifact_guard.framed_sha256.clone().finalize().into();
        let valid = artifact_guard.written == artifact_guard.descriptor.size_bytes
            && streamed_digest == artifact_guard.descriptor.sha256
            && validate_kagemusha_recursive_spend_artifact_spool_v4(&mut artifact_guard).is_ok()
            && seal_kagemusha_recursive_spend_artifact_read_only_v4(&mut artifact_guard).is_ok()
            && validate_kagemusha_recursive_spend_artifact_spool_v4(&mut artifact_guard).is_ok()
            && artifact_guard.retained_read_only.is_none()
            && artifact_guard.staging_path.is_none()
            && artifact_guard.sealed_read_only
            && artifact_guard
                .file
                .as_ref()
                .is_some_and(kagemusha_recursive_spend_file_is_read_only_v4);
        if !valid {
            artifact_guard.failed = true;
            drop(artifact_guard);
            let mut registry = kagemusha_recursive_spend_artifact_registry_v4()
                .lock()
                .map_err(|_| KagemushaArtifactError)?;
            let removed = registry.remove(&handle);
            close_kagemusha_recursive_spend_artifact_v4(removed.as_ref().unwrap_or(&artifact));
            return Err(KagemushaArtifactError);
        }
        artifact_guard.ready = true;
        Ok(())
    })())
}

/// Cancel an in-progress V4 ingest or release a finalized V4 spool.
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_kagemusha_recursive_spend_artifact_cancel_v4(
    handle: u64,
) -> c_int {
    bridge_result_to_code((|| {
        require_kagemusha_recursive_spend_production_promotion_v4()?;
        if !is_kagemusha_recursive_spend_artifact_handle_v4(handle) {
            return Err(KagemushaArtifactError);
        }
        let mut registry = kagemusha_recursive_spend_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?;
        let artifact = registry.remove(&handle).ok_or(KagemushaArtifactError)?;
        close_kagemusha_recursive_spend_artifact_v4(&artifact);
        Ok(())
    })())
}

fn install_authenticated_kagemusha_recursive_spend_artifact_set_v4(
    promotion_record: KagemushaRecursiveSpendPromotedReleaseV4,
    authenticated_release: KagemushaAuthenticatedReleaseV4,
    handles: [u64; KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4],
) -> BridgeResult<()> {
    require_kagemusha_recursive_spend_production_promotion_v4()?;
    promotion_record
        .validate_against_authenticated_release(&authenticated_release)
        .map_err(|_| KagemushaArtifactError)?;
    let manifest = authenticated_release.manifest().clone();
    let expected_manifest_sha256 = authenticated_release.manifest_sha256();
    let unique_handles = handles.iter().copied().collect::<HashSet<_>>();
    if unique_handles.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        || handles
            .iter()
            .any(|handle| !is_kagemusha_recursive_spend_artifact_handle_v4(*handle))
    {
        return Err(KagemushaArtifactError);
    }

    let expected_artifact_order = manifest
        .profiles
        .iter()
        .flat_map(|profile| {
            profile
                .artifacts
                .iter()
                .cloned()
                .map(move |descriptor| (profile.parity, descriptor))
        })
        .collect::<Vec<_>>();
    let expected_descriptors = expected_artifact_order
        .iter()
        .map(|(_, descriptor)| descriptor.sha256)
        .collect::<HashSet<_>>();
    if expected_artifact_order.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        || expected_descriptors.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
    {
        return Err(KagemushaArtifactError);
    }

    // Snapshot exact handle identities and independent read-only descriptors
    // under the registry lock. Expensive source qualification runs after this
    // lock is released; cancellation can win concurrently, in which case the
    // identity recheck below fails without rotating the active release.
    let (source_artifacts, snapshots) = {
        let registry = kagemusha_recursive_spend_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?;
        let mut artifacts_by_descriptor =
            HashMap::with_capacity(KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4);
        let mut observed_descriptors =
            HashSet::with_capacity(KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4);
        for handle in &handles {
            let artifact = registry
                .get(handle)
                .cloned()
                .ok_or(KagemushaArtifactError)?;
            let mut artifact_guard = artifact.lock().map_err(|_| KagemushaArtifactError)?;
            if !artifact_guard.ready
                || artifact_guard.failed
                || !artifact_guard.sealed_read_only
                || artifact_guard.retained_read_only.is_some()
                || artifact_guard.staging_path.is_some()
                || artifact_guard.file.is_none()
                || artifact_guard.manifest_sha256 != expected_manifest_sha256
                || artifact_guard.manifest != manifest
                || !expected_descriptors.contains(&artifact_guard.descriptor.sha256)
                || !observed_descriptors.insert(artifact_guard.descriptor.sha256)
            {
                return Err(KagemushaArtifactError);
            }
            validate_kagemusha_recursive_spend_artifact_spool_v4(&mut artifact_guard)?;
            let source_file = artifact_guard
                .file
                .as_ref()
                .ok_or(KagemushaArtifactError)?
                .try_clone()
                .map_err(|_| KagemushaArtifactError)?;
            let descriptor = artifact_guard.descriptor.clone();
            require_sealed_kagemusha_recursive_spend_artifact_v4(
                &source_file,
                descriptor.size_bytes,
            )?;
            let parity = expected_artifact_order
                .iter()
                .find(|(_, expected)| expected == &descriptor)
                .map(|(parity, _)| *parity)
                .ok_or(KagemushaArtifactError)?;
            drop(artifact_guard);
            artifacts_by_descriptor.insert(
                descriptor.sha256,
                (
                    *handle,
                    artifact,
                    KagemushaRecursiveSpendInstalledArtifactV4 {
                        parity,
                        descriptor,
                        file: Arc::new(Mutex::new(source_file)),
                    },
                ),
            );
        }
        if observed_descriptors != expected_descriptors {
            return Err(KagemushaArtifactError);
        }
        let mut source_artifacts = Vec::with_capacity(KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4);
        let mut snapshots = Vec::with_capacity(KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4);
        for (_, descriptor) in &expected_artifact_order {
            let (handle, artifact, source_artifact) = artifacts_by_descriptor
                .remove(&descriptor.sha256)
                .ok_or(KagemushaArtifactError)?;
            snapshots.push((handle, artifact, descriptor.clone()));
            source_artifacts.push(source_artifact);
        }
        (source_artifacts, snapshots)
    };

    let source = Arc::new(KagemushaRecursiveSpendInstalledArtifactSourceV4::new(
        authenticated_release,
        source_artifacts,
    )?);
    // Semantic qualification is deliberately outside the ingest-registry
    // lock. Core owns both authentication passes, bounded key parsers, exact
    // payload consumption, and one-parity-at-a-time material residency.
    let qualification_source: Arc<
        dyn kagemusha_artifact_source_v4::KagemushaAuthenticatedArtifactSourceV4,
    > = source.clone();
    let qualified_source = Arc::new(
        kagemusha_artifact_source_v4::qualify_kagemusha_authenticated_artifact_source_v4(
            qualification_source,
        )
        .map_err(|_| KagemushaArtifactError)?,
    );
    let installed = Arc::new(KagemushaRecursiveSpendInstalledArtifactSetV4 {
        promotion_record,
        manifest_sha256: expected_manifest_sha256,
        source,
        qualified_source,
    });
    installed.validate_live_inventory()?;
    // Linearize consumption only if every handle still denotes the exact Arc
    // qualified above. A cancellation or replacement leaves both the handles
    // that remain and the previously active generation untouched.
    let mut registry = kagemusha_recursive_spend_artifact_registry_v4()
        .lock()
        .map_err(|_| KagemushaArtifactError)?;
    for (handle, snapshot, descriptor) in &snapshots {
        let current = registry.get(handle).ok_or(KagemushaArtifactError)?;
        if !Arc::ptr_eq(current, snapshot) {
            return Err(KagemushaArtifactError);
        }
        let artifact = current.lock().map_err(|_| KagemushaArtifactError)?;
        if !artifact.ready
            || artifact.failed
            || !artifact.sealed_read_only
            || artifact.retained_read_only.is_some()
            || artifact.staging_path.is_some()
            || artifact.descriptor != *descriptor
            || artifact.manifest_sha256 != expected_manifest_sha256
            || artifact.manifest != manifest
            || artifact.file.as_ref().is_none_or(|file| {
                require_sealed_kagemusha_recursive_spend_artifact_v4(file, descriptor.size_bytes)
                    .is_err()
            })
        {
            return Err(KagemushaArtifactError);
        }
    }
    let mut active = kagemusha_recursive_spend_installed_artifact_set_registry_v4()
        .lock()
        .map_err(|_| KagemushaArtifactError)?;
    for (handle, snapshot, _) in &snapshots {
        let removed = registry.remove(handle).ok_or(KagemushaArtifactError)?;
        if !Arc::ptr_eq(&removed, snapshot) {
            return Err(KagemushaArtifactError);
        }
    }
    *active = Some(installed);
    Ok(())
}

/// Authenticate a promoted release and atomically install its exact eight ABI-21
/// Params/PK/VK/Bootstrap artifacts. No V3 handle, manifest, or unsigned
/// candidate participates.
#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_artifact_set_install_v4(
    manifest_norito_ptr: *const c_uchar,
    manifest_norito_len: c_ulong,
    expected_manifest_sha256_ptr: *const c_uchar,
    expected_manifest_sha256_len: c_ulong,
    trusted_policy_norito_ptr: *const c_uchar,
    trusted_policy_norito_len: c_ulong,
    release_attestation_norito_ptr: *const c_uchar,
    release_attestation_norito_len: c_ulong,
    benchmark_evidence_ptr: *const c_uchar,
    benchmark_evidence_len: c_ulong,
    cryptographic_review_ptr: *const c_uchar,
    cryptographic_review_len: c_ulong,
    promotion_record_norito_ptr: *const c_uchar,
    promotion_record_norito_len: c_ulong,
    handles_ptr: *const u64,
    handles_len: c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        let _permit = try_acquire_kagemusha_heavy_proof_permit_v4()?;
        require_kagemusha_recursive_spend_production_promotion_v4()?;
        if trusted_policy_norito_ptr.is_null()
            || release_attestation_norito_ptr.is_null()
            || benchmark_evidence_ptr.is_null()
            || cryptographic_review_ptr.is_null()
            || promotion_record_norito_ptr.is_null()
            || handles_ptr.is_null()
        {
            return Err(NullPointerError);
        }
        if trusted_policy_norito_len == 0
            || trusted_policy_norito_len > KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_POLICY_BYTES_V1
            || release_attestation_norito_len == 0
            || release_attestation_norito_len
                > KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_ATTESTATION_BYTES_V1
            || benchmark_evidence_len == 0
            || benchmark_evidence_len > KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1
            || cryptographic_review_len == 0
            || cryptographic_review_len > KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1
            || promotion_record_norito_len == 0
            || promotion_record_norito_len
                > KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_PROMOTION_BYTES_V4
            || handles_len != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 as c_ulong
        {
            return Err(KagemushaArtifactError);
        }
        let (manifest, expected_manifest_sha256) = decode_kagemusha_recursive_spend_manifest_v4(
            manifest_norito_ptr,
            manifest_norito_len,
            expected_manifest_sha256_ptr,
            expected_manifest_sha256_len,
        )?;
        // Snapshot unaligned caller-owned handles before the comparatively
        // expensive release verification. The authenticated inventory cannot
        // be changed by a concurrent caller after this point.
        let handles: [u64; KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4] =
            std::array::from_fn(|index| unsafe { ptr::read_unaligned(handles_ptr.add(index)) });
        let policy_bytes = unsafe {
            read_kagemusha_archive(
                (trusted_policy_norito_ptr, trusted_policy_norito_len),
                KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_POLICY_BYTES_V1 as usize,
            )?
        };
        let attestation_bytes = unsafe {
            read_kagemusha_archive(
                (
                    release_attestation_norito_ptr,
                    release_attestation_norito_len,
                ),
                KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_ATTESTATION_BYTES_V1 as usize,
            )?
        };
        let benchmark_evidence = unsafe {
            read_kagemusha_archive(
                (benchmark_evidence_ptr, benchmark_evidence_len),
                KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1 as usize,
            )?
        };
        let cryptographic_review = unsafe {
            read_kagemusha_archive(
                (cryptographic_review_ptr, cryptographic_review_len),
                KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1 as usize,
            )?
        };
        let promotion_record_bytes = unsafe {
            read_kagemusha_archive(
                (promotion_record_norito_ptr, promotion_record_norito_len),
                KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_PROMOTION_BYTES_V4 as usize,
            )?
        };
        let trusted_policy = decode_canonical_kagemusha_archive::<
            offline::KagemushaRecursiveSpendReleasePolicyV1,
        >(&policy_bytes)
        .map_err(|_| KagemushaArtifactError)?;
        let release_attestation = decode_canonical_kagemusha_archive::<
            offline::KagemushaRecursiveSpendReleaseAttestationV4,
        >(&attestation_bytes)
        .map_err(|_| KagemushaArtifactError)?;
        let promotion_record = decode_canonical_kagemusha_archive::<
            KagemushaRecursiveSpendPromotedReleaseV4,
        >(&promotion_record_bytes)
        .map_err(|_| KagemushaArtifactError)?;
        let release_record = offline::KagemushaRecursiveSpendReleaseRecordV4 {
            manifest: manifest.clone(),
            release_attestation,
            physical_device_benchmark_summary: benchmark_evidence,
            cryptographic_review_summary: cryptographic_review,
            promotion_record,
        };
        let authenticated = release_record
            .authenticate(&trusted_policy)
            .map_err(|_| KagemushaArtifactError)?;
        if authenticated.manifest() != &manifest
            || authenticated.manifest_sha256() != expected_manifest_sha256
        {
            return Err(KagemushaArtifactError);
        }
        run_kagemusha_recursive_spend_worker_v4("krv4-install", KagemushaArtifactError, move || {
            install_authenticated_kagemusha_recursive_spend_artifact_set_v4(
                release_record.promotion_record,
                authenticated,
                handles,
            )
        })
    })())
}

/// Report whether the exact canonical V4 manifest is the active installed set.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_artifact_set_is_installed_v4(
    manifest_norito_ptr: *const c_uchar,
    manifest_norito_len: c_ulong,
    expected_manifest_sha256_ptr: *const c_uchar,
    expected_manifest_sha256_len: c_ulong,
    out_installed: *mut u8,
) -> c_int {
    if !out_installed.is_null() {
        unsafe { *out_installed = 0 };
    }
    bridge_result_to_code((|| {
        require_kagemusha_recursive_spend_production_promotion_v4()?;
        if out_installed.is_null() {
            return Err(NullPointerError);
        }
        let (manifest, expected_manifest_sha256) = decode_kagemusha_recursive_spend_manifest_v4(
            manifest_norito_ptr,
            manifest_norito_len,
            expected_manifest_sha256_ptr,
            expected_manifest_sha256_len,
        )?;
        let installed = kagemusha_recursive_spend_installed_artifact_set_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?
            .clone();
        if installed.as_ref().is_some_and(|installed| {
            installed.manifest_sha256 == expected_manifest_sha256
                && installed.manifest() == &manifest
                && installed.validate_live_inventory().is_ok()
        }) {
            unsafe { *out_installed = 1 };
        }
        Ok(())
    })())
}

/// Copy the SHA-256 identity of the currently installed authenticated ABI-21 release.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_installed_manifest_sha256_v4(
    out_manifest_sha256: *mut c_uchar,
    out_manifest_sha256_len: c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        if out_manifest_sha256.is_null() || out_manifest_sha256_len != 32 {
            return Err(NullPointerError);
        }
        let installed = require_kagemusha_recursive_spend_installed_artifact_set_v4()?;
        installed.validate_live_inventory()?;
        unsafe {
            std::ptr::copy_nonoverlapping(
                installed.manifest_sha256.as_ptr(),
                out_manifest_sha256,
                installed.manifest_sha256.len(),
            );
        }
        Ok(())
    })())
}

/// Release the active V4 generation only when its exact digest still matches.
/// A stale session cannot uninstall a newer release; repeating a successful
/// uninstall remains idempotent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_artifact_set_uninstall_v4(
    expected_manifest_sha256_ptr: *const c_uchar,
    expected_manifest_sha256_len: c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        require_kagemusha_recursive_spend_production_promotion_v4()?;
        if expected_manifest_sha256_ptr.is_null() {
            return Err(NullPointerError);
        }
        if expected_manifest_sha256_len != 32 {
            return Err(KagemushaArtifactError);
        }
        let expected_manifest_sha256 = unsafe {
            read_kagemusha_digest(
                (expected_manifest_sha256_ptr, expected_manifest_sha256_len),
                KagemushaArtifactError,
            )
        }?;
        if expected_manifest_sha256 == [0; 32] {
            return Err(KagemushaArtifactError);
        }
        let mut installed = kagemusha_recursive_spend_installed_artifact_set_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?;
        match installed.as_ref() {
            Some(active) if active.manifest_sha256 != expected_manifest_sha256 => {
                return Err(KagemushaArtifactError);
            }
            Some(_) => *installed = None,
            None => {}
        }
        Ok(())
    })())
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn decode_kagemusha_candidate_evidence_lab_candidate_v4(
    candidate_norito_ptr: *const c_uchar,
    candidate_norito_len: c_ulong,
    expected_candidate_sha256_ptr: *const c_uchar,
    expected_candidate_sha256_len: c_ulong,
) -> BridgeResult<(
    offline::KagemushaRecursiveSpendCandidateV4,
    [u8; 32],
    [u8; 32],
)> {
    require_kagemusha_candidate_evidence_lab_preproduction_v4()?;
    if candidate_norito_ptr.is_null() || expected_candidate_sha256_ptr.is_null() {
        return Err(NullPointerError);
    }
    if candidate_norito_len == 0
        || candidate_norito_len > KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4
        || expected_candidate_sha256_len != 32
    {
        return Err(KagemushaArtifactError);
    }
    let candidate_bytes = unsafe {
        read_kagemusha_archive(
            (candidate_norito_ptr, candidate_norito_len),
            KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4 as usize,
        )
    }?;
    let expected_candidate_sha256 = unsafe {
        read_kagemusha_digest(
            (expected_candidate_sha256_ptr, expected_candidate_sha256_len),
            KagemushaArtifactError,
        )
    }?;
    if expected_candidate_sha256 == [0; 32]
        || <[u8; 32]>::from(Sha256::digest(&candidate_bytes)) != expected_candidate_sha256
    {
        return Err(KagemushaArtifactError);
    }
    let candidate =
        decode_canonical_kagemusha_archive::<offline::KagemushaRecursiveSpendCandidateV4>(
            &candidate_bytes,
        )
        .map_err(|_| KagemushaArtifactError)?;
    candidate.validate().map_err(|_| KagemushaArtifactError)?;
    if candidate.sha256().map_err(|_| KagemushaArtifactError)? != expected_candidate_sha256 {
        return Err(KagemushaArtifactError);
    }
    let manifest_bytes =
        norito::to_bytes(&candidate.manifest).map_err(|_| KagemushaArtifactError)?;
    let manifest_sha256: [u8; 32] = Sha256::digest(manifest_bytes).into();
    if manifest_sha256 == [0; 32] {
        return Err(KagemushaArtifactError);
    }
    Ok((candidate, expected_candidate_sha256, manifest_sha256))
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn build_kagemusha_candidate_evidence_lab_accepted_identity_v4(
    candidate: &offline::KagemushaRecursiveSpendCandidateV4,
    candidate_sha256: [u8; 32],
    manifest_sha256: [u8; 32],
) -> BridgeResult<KagemushaCandidateEvidenceLabAcceptedIdentityV2> {
    use offline::{
        KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_ROLES_V4, KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
    };
    candidate.validate().map_err(|_| KagemushaArtifactError)?;
    let descriptors = candidate
        .manifest
        .profiles
        .iter()
        .flat_map(|profile| profile.artifacts.iter())
        .collect::<Vec<_>>();
    if descriptors.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 {
        return Err(KagemushaArtifactError);
    }
    let artifacts = KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_ROLES_V4
        .iter()
        .zip(descriptors)
        .map(
            |(role, descriptor)| KagemushaCandidateEvidenceLabArtifactIdentityV2 {
                role: (*role).to_owned(),
                framed_size_bytes: descriptor.size_bytes,
                framed_sha256: descriptor.sha256,
                payload_size_bytes: descriptor.payload_size_bytes,
                payload_sha256: descriptor.payload_sha256,
            },
        )
        .collect::<Vec<_>>();
    let mut inventory_hasher = Sha256::new();
    for artifact in &artifacts {
        inventory_hasher.update(artifact.role.as_bytes());
        inventory_hasher.update([0]);
        inventory_hasher.update(artifact.framed_size_bytes.to_string().as_bytes());
        inventory_hasher.update([0]);
        inventory_hasher.update(hex::encode(artifact.framed_sha256).as_bytes());
        inventory_hasher.update([0]);
        inventory_hasher.update(artifact.payload_size_bytes.to_string().as_bytes());
        inventory_hasher.update([0]);
        inventory_hasher.update(hex::encode(artifact.payload_sha256).as_bytes());
        inventory_hasher.update(b"\n");
    }
    Ok(KagemushaCandidateEvidenceLabAcceptedIdentityV2 {
        schema: "iroha.kagemusha.recursive_spend.candidate_evidence_lab.accepted_identity.v2"
            .to_owned(),
        version: 2,
        candidate_record_sha256: candidate_sha256,
        candidate_manifest_sha256: manifest_sha256,
        native_accepted_inventory_sha256: inventory_hasher.finalize().into(),
        production_capability_observed: false,
        generation: candidate.manifest.generation.clone(),
        source_commit: candidate.manifest.source_commit.clone(),
        source_tree_sha256: candidate.manifest.source_tree_sha256,
        source_repo_dirty: candidate.manifest.source_repo_dirty,
        bridge_abi_version: KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4,
        artifacts,
    })
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
fn validate_kagemusha_candidate_evidence_lab_ordered_inventory_v4(
    handles: &[u64],
    observed_descriptor_sha256: &[[u8; 32]],
    expected_descriptor_sha256: &[[u8; 32]],
) -> BridgeResult<()> {
    if handles.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        || observed_descriptor_sha256.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        || expected_descriptor_sha256.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        || handles.iter().copied().collect::<HashSet<_>>().len()
            != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        || handles
            .iter()
            .any(|handle| !is_kagemusha_candidate_evidence_lab_artifact_handle_v4(*handle))
        || expected_descriptor_sha256.contains(&[0; 32])
        || expected_descriptor_sha256
            .iter()
            .copied()
            .collect::<HashSet<_>>()
            .len()
            != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        || observed_descriptor_sha256 != expected_descriptor_sha256
    {
        return Err(KagemushaArtifactError);
    }
    Ok(())
}

/// Begin streaming one exact candidate-bound KRV4 artifact. This symbol is
/// absent from normal bridge builds and uses a disjoint handle namespace.
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_begin_v4(
    candidate_norito_ptr: *const c_uchar,
    candidate_norito_len: c_ulong,
    expected_candidate_sha256_ptr: *const c_uchar,
    expected_candidate_sha256_len: c_ulong,
    expected_artifact_sha256_ptr: *const c_uchar,
    expected_artifact_sha256_len: c_ulong,
    out_handle: *mut u64,
) -> c_int {
    if !out_handle.is_null() {
        unsafe { *out_handle = 0 };
    }
    bridge_result_to_code((|| {
        if out_handle.is_null() || expected_artifact_sha256_ptr.is_null() {
            return Err(NullPointerError);
        }
        if expected_artifact_sha256_len != 32 {
            return Err(KagemushaArtifactError);
        }
        let (candidate, candidate_sha256, manifest_sha256) =
            decode_kagemusha_candidate_evidence_lab_candidate_v4(
                candidate_norito_ptr,
                candidate_norito_len,
                expected_candidate_sha256_ptr,
                expected_candidate_sha256_len,
            )?;
        let expected_artifact_sha256 = unsafe {
            read_kagemusha_digest(
                (expected_artifact_sha256_ptr, expected_artifact_sha256_len),
                KagemushaArtifactError,
            )
        }?;
        let mut matches = candidate
            .manifest
            .profiles
            .iter()
            .flat_map(|profile| profile.artifacts.iter())
            .filter(|artifact| artifact.sha256 == expected_artifact_sha256);
        let descriptor = matches.next().cloned().ok_or(KagemushaArtifactError)?;
        if expected_artifact_sha256 == [0; 32] || matches.next().is_some() {
            return Err(KagemushaArtifactError);
        }
        let mut registry = kagemusha_candidate_evidence_lab_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?;
        if registry.len() >= KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_SESSIONS_V4 {
            return Err(KagemushaArtifactError);
        }
        let mut declared_bytes = descriptor.size_bytes;
        for active in registry.values() {
            let active = active.lock().map_err(|_| KagemushaArtifactError)?;
            if active.state.descriptor.sha256 == descriptor.sha256 {
                return Err(KagemushaArtifactError);
            }
            declared_bytes = declared_bytes
                .checked_add(active.state.descriptor.size_bytes)
                .ok_or(KagemushaArtifactError)?;
        }
        if declared_bytes > KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_DECLARED_BYTES_V4 {
            return Err(KagemushaArtifactError);
        }
        let mut handle = None;
        for _ in 0..32 {
            let counter = KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_HANDLES_V4
                .fetch_add(1, Ordering::Relaxed)
                & KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_HANDLE_COUNTER_MASK_V4;
            if counter == 0 {
                continue;
            }
            let candidate_handle =
                KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_HANDLE_NAMESPACE_V4 | counter;
            if !registry.contains_key(&candidate_handle) {
                handle = Some(candidate_handle);
                break;
            }
        }
        let handle = handle.ok_or(KagemushaArtifactError)?;
        registry.insert(
            handle,
            Arc::new(Mutex::new(KagemushaCandidateEvidenceLabArtifactIngestV4 {
                candidate,
                candidate_sha256,
                manifest_sha256,
                state: KagemushaArtifactIngestStateV4 {
                    descriptor,
                    file: Some(open_kagemusha_candidate_evidence_lab_artifact_v4()?),
                    framed_sha256: Sha256::new(),
                    written: 0,
                    ready: false,
                    failed: false,
                },
            })),
        );
        unsafe { *out_handle = handle };
        Ok(())
    })())
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_write_v4(
    handle: u64,
    chunk_ptr: *const c_uchar,
    chunk_len: c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        require_kagemusha_candidate_evidence_lab_preproduction_v4()?;
        if !is_kagemusha_candidate_evidence_lab_artifact_handle_v4(handle) {
            return Err(KagemushaArtifactError);
        }
        let artifact = kagemusha_candidate_evidence_lab_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?
            .get(&handle)
            .cloned()
            .ok_or(KagemushaArtifactError)?;
        let mut artifact = artifact.lock().map_err(|_| KagemushaArtifactError)?;
        unsafe { append_kagemusha_artifact_chunk_v4(&mut artifact, chunk_ptr, chunk_len) }
    })())
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_finalize_v4(
    handle: u64,
) -> c_int {
    bridge_result_to_code((|| {
        let _permit = try_acquire_kagemusha_heavy_proof_permit_v4()?;
        require_kagemusha_candidate_evidence_lab_preproduction_v4()?;
        if !is_kagemusha_candidate_evidence_lab_artifact_handle_v4(handle) {
            return Err(KagemushaArtifactError);
        }
        let artifact = kagemusha_candidate_evidence_lab_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?
            .get(&handle)
            .cloned()
            .ok_or(KagemushaArtifactError)?;
        let mut guard = artifact.lock().map_err(|_| KagemushaArtifactError)?;
        if guard.state.ready || guard.state.failed {
            return Err(KagemushaArtifactError);
        }
        let streamed_digest: [u8; 32] = guard.state.framed_sha256.clone().finalize().into();
        let valid = guard.state.written == guard.state.descriptor.size_bytes
            && streamed_digest == guard.state.descriptor.sha256
            && validate_kagemusha_candidate_evidence_lab_artifact_spool_v4(&mut guard).is_ok();
        if !valid {
            guard.state.failed = true;
            drop(guard);
            let removed = kagemusha_candidate_evidence_lab_artifact_registry_v4()
                .lock()
                .map_err(|_| KagemushaArtifactError)?
                .remove(&handle);
            close_kagemusha_candidate_evidence_lab_artifact_v4(
                removed.as_ref().unwrap_or(&artifact),
            );
            return Err(KagemushaArtifactError);
        }
        guard.state.ready = true;
        Ok(())
    })())
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_cancel_v4(
    handle: u64,
) -> c_int {
    bridge_result_to_code((|| {
        require_kagemusha_candidate_evidence_lab_preproduction_v4()?;
        if !is_kagemusha_candidate_evidence_lab_artifact_handle_v4(handle) {
            return Err(KagemushaArtifactError);
        }
        let artifact = kagemusha_candidate_evidence_lab_artifact_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?
            .remove(&handle)
            .ok_or(KagemushaArtifactError)?;
        close_kagemusha_candidate_evidence_lab_artifact_v4(&artifact);
        Ok(())
    })())
}

/// Atomically accept exactly eight *ordered* candidate artifacts after the
/// core KRV4 parser validates every framed header and payload.
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_install_v4(
    candidate_norito_ptr: *const c_uchar,
    candidate_norito_len: c_ulong,
    expected_candidate_sha256_ptr: *const c_uchar,
    expected_candidate_sha256_len: c_ulong,
    handles_ptr: *const u64,
    handles_len: c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        let _permit = try_acquire_kagemusha_heavy_proof_permit_v4()?;
        if handles_ptr.is_null()
            || handles_len != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 as c_ulong
        {
            return Err(KagemushaArtifactError);
        }
        let (candidate, candidate_sha256, manifest_sha256) =
            decode_kagemusha_candidate_evidence_lab_candidate_v4(
                candidate_norito_ptr,
                candidate_norito_len,
                expected_candidate_sha256_ptr,
                expected_candidate_sha256_len,
            )?;
        let handles: [u64; KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4] =
            std::array::from_fn(|index| unsafe { ptr::read_unaligned(handles_ptr.add(index)) });
        run_kagemusha_recursive_spend_worker_v4(
            "krv4-lab-inst",
            KagemushaArtifactError,
            move || {
                let descriptors = candidate
                    .manifest
                    .profiles
                    .iter()
                    .flat_map(|profile| profile.artifacts.iter())
                    .collect::<Vec<_>>();
                if descriptors.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 {
                    return Err(KagemushaArtifactError);
                }
                let mut registry = kagemusha_candidate_evidence_lab_artifact_registry_v4()
                    .lock()
                    .map_err(|_| KagemushaArtifactError)?;
                let observed_descriptor_sha256 = handles
                    .iter()
                    .map(|handle| {
                        let artifact = registry
                            .get(handle)
                            .ok_or(KagemushaArtifactError)?
                            .lock()
                            .map_err(|_| KagemushaArtifactError)?;
                        Ok(artifact.state.descriptor.sha256)
                    })
                    .collect::<BridgeResult<Vec<_>>>()?;
                let expected_descriptor_sha256 = descriptors
                    .iter()
                    .map(|descriptor| descriptor.sha256)
                    .collect::<Vec<_>>();
                validate_kagemusha_candidate_evidence_lab_ordered_inventory_v4(
                    &handles,
                    &observed_descriptor_sha256,
                    &expected_descriptor_sha256,
                )?;
                let mut artifacts = Vec::with_capacity(KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4);
                for (handle, descriptor) in handles.iter().zip(descriptors) {
                    let artifact = registry
                        .get(handle)
                        .cloned()
                        .ok_or(KagemushaArtifactError)?;
                    {
                        let mut guard = artifact.lock().map_err(|_| KagemushaArtifactError)?;
                        if !guard.state.ready
                            || guard.state.failed
                            || guard.state.file.is_none()
                            || guard.candidate != candidate
                            || guard.candidate_sha256 != candidate_sha256
                            || guard.manifest_sha256 != manifest_sha256
                            || &guard.state.descriptor != descriptor
                        {
                            return Err(KagemushaArtifactError);
                        }
                        validate_kagemusha_candidate_evidence_lab_artifact_spool_v4(&mut guard)?;
                    }
                    artifacts.push(artifact);
                }
                let accepted_identity =
                    build_kagemusha_candidate_evidence_lab_accepted_identity_v4(
                        &candidate,
                        candidate_sha256,
                        manifest_sha256,
                    )?;
                let installed = Arc::new(KagemushaCandidateEvidenceLabInstalledArtifactSetV4 {
                    candidate,
                    candidate_sha256,
                    manifest_sha256,
                    artifacts,
                    accepted_identity,
                });
                installed.validate_live_inventory()?;
                for profile in &installed.manifest().profiles {
                    for descriptor in &profile.artifacts {
                        drop(installed.candidate_payload(profile.parity, descriptor.kind)?);
                    }
                }
                drop(installed.parsed_verifier()?);
                drop(installed.parsed_prover()?);
                let mut active = kagemusha_candidate_evidence_lab_installed_registry_v4()
                    .lock()
                    .map_err(|_| KagemushaArtifactError)?;
                for handle in &handles {
                    let removed = registry.remove(handle);
                    debug_assert!(removed.is_some());
                }
                *active = Some(installed);
                Ok(())
            },
        )
    })())
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_is_installed_v4(
    candidate_norito_ptr: *const c_uchar,
    candidate_norito_len: c_ulong,
    expected_candidate_sha256_ptr: *const c_uchar,
    expected_candidate_sha256_len: c_ulong,
    out_installed: *mut u8,
) -> c_int {
    if !out_installed.is_null() {
        unsafe { *out_installed = 0 };
    }
    bridge_result_to_code((|| {
        if out_installed.is_null() {
            return Err(NullPointerError);
        }
        let (candidate, candidate_sha256, manifest_sha256) =
            decode_kagemusha_candidate_evidence_lab_candidate_v4(
                candidate_norito_ptr,
                candidate_norito_len,
                expected_candidate_sha256_ptr,
                expected_candidate_sha256_len,
            )?;
        let active = kagemusha_candidate_evidence_lab_installed_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?
            .clone();
        if active.as_ref().is_some_and(|installed| {
            installed.candidate == candidate
                && installed.candidate_sha256 == candidate_sha256
                && installed.manifest_sha256 == manifest_sha256
                && installed.validate_live_inventory().is_ok()
        }) {
            unsafe { *out_installed = 1 };
        }
        Ok(())
    })())
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_accepted_identity_v4(
    out_identity_ptr: *mut *mut c_uchar,
    out_identity_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_identity_ptr, out_identity_len)?;
        let installed = require_kagemusha_candidate_evidence_lab_installed_v4()?;
        let archive =
            norito::to_bytes(&installed.accepted_identity).map_err(|_| KagemushaArtifactError)?;
        unsafe { write_kagemusha_archive_bridge(out_identity_ptr, out_identity_len, &archive) }
    })())
}

#[doc = "Execute the candidate-only proof phase on a physical iOS process.\n\nSimulator and non-iOS feature builds retain an explicit rejecting symbol so\na candidate harness cannot silently fall back to another execution target."]
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_apple_proof_phase_v1(
    candidate_path_ptr: *const c_uchar,
    candidate_path_len: c_ulong,
    roster_path_ptr: *const c_uchar,
    roster_path_len: c_ulong,
    artifact_root_path_ptr: *const c_uchar,
    artifact_root_path_len: c_ulong,
    scenario_path_ptr: *const c_uchar,
    scenario_path_len: c_ulong,
    launch_nonce_ptr: *const c_uchar,
    launch_nonce_len: c_ulong,
    out_checkpoint_ptr: *mut *mut c_uchar,
    out_checkpoint_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_checkpoint_ptr, out_checkpoint_len);
    #[cfg(all(target_os = "ios", not(target_abi = "sim")))]
    {
        return unsafe {
            kagemusha_candidate_apple::proof_phase_bridge_v1(
                candidate_path_ptr,
                candidate_path_len,
                roster_path_ptr,
                roster_path_len,
                artifact_root_path_ptr,
                artifact_root_path_len,
                scenario_path_ptr,
                scenario_path_len,
                launch_nonce_ptr,
                launch_nonce_len,
                out_checkpoint_ptr,
                out_checkpoint_len,
            )
        };
    }
    #[cfg(not(all(target_os = "ios", not(target_abi = "sim"))))]
    {
        ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE
    }
}

/// Execute the candidate-only restart phase on a distinct physical iOS process.
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_apple_restart_phase_v1(
    candidate_path_ptr: *const c_uchar,
    candidate_path_len: c_ulong,
    roster_path_ptr: *const c_uchar,
    roster_path_len: c_ulong,
    artifact_root_path_ptr: *const c_uchar,
    artifact_root_path_len: c_ulong,
    scenario_path_ptr: *const c_uchar,
    scenario_path_len: c_ulong,
    checkpoint_ptr: *const c_uchar,
    checkpoint_len: c_ulong,
    launch_nonce_ptr: *const c_uchar,
    launch_nonce_len: c_ulong,
    out_transcript_ptr: *mut *mut c_uchar,
    out_transcript_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_transcript_ptr, out_transcript_len);
    #[cfg(all(target_os = "ios", not(target_abi = "sim")))]
    {
        return unsafe {
            kagemusha_candidate_apple::restart_phase_bridge_v1(
                candidate_path_ptr,
                candidate_path_len,
                roster_path_ptr,
                roster_path_len,
                artifact_root_path_ptr,
                artifact_root_path_len,
                scenario_path_ptr,
                scenario_path_len,
                checkpoint_ptr,
                checkpoint_len,
                launch_nonce_ptr,
                launch_nonce_len,
                out_transcript_ptr,
                out_transcript_len,
            )
        };
    }
    #[cfg(not(all(target_os = "ios", not(target_abi = "sim"))))]
    {
        ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_uninstall_v4(
    expected_candidate_sha256_ptr: *const c_uchar,
    expected_candidate_sha256_len: c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        require_kagemusha_candidate_evidence_lab_preproduction_v4()?;
        if expected_candidate_sha256_ptr.is_null() || expected_candidate_sha256_len != 32 {
            return Err(NullPointerError);
        }
        let expected = unsafe {
            read_kagemusha_digest(
                (expected_candidate_sha256_ptr, expected_candidate_sha256_len),
                KagemushaArtifactError,
            )
        }?;
        if expected == [0; 32] {
            return Err(KagemushaArtifactError);
        }
        let mut active = kagemusha_candidate_evidence_lab_installed_registry_v4()
            .lock()
            .map_err(|_| KagemushaArtifactError)?;
        match active.as_ref() {
            Some(installed) if installed.candidate_sha256 != expected => {
                return Err(KagemushaArtifactError);
            }
            Some(_) => *active = None,
            None => {}
        }
        Ok(())
    })())
}

#[doc = "Build the canonical unsigned online-to-offline request from a Torii\nnext-zero Merkle path and local confidential note secrets.\n\nThe input is the local-only `KagemushaTopUpShieldBuildRequestV4`; output is\na canonical `KagemushaRecursiveSpendTopUpUnsignedV4`. Secret key material\nis wiped before this function returns and is never included in output."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_topup_shield_build_unsigned_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_unsigned_ptr: *mut *mut c_uchar,
    out_unsigned_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_unsigned_ptr, out_unsigned_len)?;
        let _permit = try_acquire_kagemusha_heavy_proof_permit_v4()?;
        let bytes = Zeroizing::new(unsafe {
            read_kagemusha_archive_bytes_bounded(
                request_norito_ptr,
                request_norito_len,
                KAGEMUSHA_TOPUP_MAX_V4,
            )
        }?);
        let unsigned = kagemusha_topup_shield_build_unsigned_from_archive_v4(&bytes)?;
        let archive = norito::to_bytes(&unsigned).map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_unsigned_ptr, out_unsigned_len, &archive) }
    })())
}

#[doc = "Compute the authorization digest for a canonical unsigned ABI-21 top-up.\n\nRecursive init happens locally only after Torii returns the finalized\ntop-up anchor and consensus proof, so no lineage proving artifact is\nconsumed here."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_topup_unsigned_payload_digest_v4(
    unsigned_norito_ptr: *const c_uchar,
    unsigned_norito_len: c_ulong,
    out_digest_ptr: *mut *mut c_uchar,
    out_digest_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_digest_ptr, out_digest_len)?;
        let bytes = unsafe {
            read_kagemusha_archive(
                (unsigned_norito_ptr, unsigned_norito_len),
                KAGEMUSHA_TOPUP_MAX_V4,
            )
        }?;
        let unsigned =
            decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendTopUpUnsignedV4>(&bytes)?;
        let digest = unsigned.digest().map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_digest_ptr, out_digest_len, &digest) }
    })())
}

/// Attach a verified payer authorization to canonical unsigned top-up fields.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_topup_finalize_request_v4(
    unsigned_norito_ptr: *const c_uchar,
    unsigned_norito_len: c_ulong,
    authorization_norito_ptr: *const c_uchar,
    authorization_norito_len: c_ulong,
    out_request_ptr: *mut *mut c_uchar,
    out_request_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_request_ptr, out_request_len)?;
        let unsigned_bytes = unsafe {
            read_kagemusha_archive(
                (unsigned_norito_ptr, unsigned_norito_len),
                KAGEMUSHA_TOPUP_MAX_V4,
            )
        }?;
        let authorization_bytes = unsafe {
            read_kagemusha_archive(
                (authorization_norito_ptr, authorization_norito_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?;
        let unsigned = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendTopUpUnsignedV4>(
            &unsigned_bytes,
        )?;
        let authorization = decode_canonical_kagemusha_archive::<KagemushaRequestAuthorizationV2>(
            &authorization_bytes,
        )?;
        let request = unsigned
            .into_request(authorization)
            .map_err(|_| KagemushaProofError)?;
        let archive = norito::to_bytes(&request).map_err(|_| KagemushaProofError)?;
        if archive.len() > KAGEMUSHA_TOPUP_MAX_V4 {
            return Err(KagemushaProofError);
        }
        unsafe { write_kagemusha_archive_bridge(out_request_ptr, out_request_len, &archive) }
    })())
}

/// Return the authorization digest for canonical unsigned redemption fields.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_redeem_unsigned_payload_digest_v4(
    unsigned_norito_ptr: *const c_uchar,
    unsigned_norito_len: c_ulong,
    out_digest_ptr: *mut *mut c_uchar,
    out_digest_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_digest_ptr, out_digest_len)?;
        let bytes = unsafe {
            read_kagemusha_archive(
                (unsigned_norito_ptr, unsigned_norito_len),
                offline::KAGEMUSHA_RECURSIVE_SPEND_REDEEM_REQUEST_MAX_BYTES_V4,
            )
        }?;
        let unsigned = decode_canonical_kagemusha_archive::<
            offline::KagemushaRecursiveSpendRedeemUnsignedV4,
        >(&bytes)?;
        let digest = unsigned.digest().map_err(|_| KagemushaProofError)?;
        unsafe { write_kagemusha_archive_bridge(out_digest_ptr, out_digest_len, &digest) }
    })())
}

#[doc = "Attach a verified recipient authorization to the complete proof-bound redemption build result.\n\nThe prepared build result is kept intact through finalization so a partial\nredemption returns its proof-bound change bundle together with the exact\nmembership witness required to spend that change."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_redeem_finalize_request_v4(
    build_result_norito_ptr: *const c_uchar,
    build_result_norito_len: c_ulong,
    authorization_norito_ptr: *const c_uchar,
    authorization_norito_len: c_ulong,
    out_result_ptr: *mut *mut c_uchar,
    out_result_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_result_ptr, out_result_len)?;
        let build_result_bytes = unsafe {
            read_kagemusha_archive(
                (build_result_norito_ptr, build_result_norito_len),
                KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4,
            )
        }?;
        let authorization_bytes = unsafe {
            read_kagemusha_archive(
                (authorization_norito_ptr, authorization_norito_len),
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
        }?;
        let build_result = decode_canonical_kagemusha_archive::<
            KagemushaRecursiveSpendRedeemBuildResultV4,
        >(&build_result_bytes)?;
        let authorization = decode_canonical_kagemusha_archive::<KagemushaRequestAuthorizationV2>(
            &authorization_bytes,
        )?;
        let result = build_result
            .into_redeem_result(authorization)
            .map_err(|_| KagemushaProofError)?;
        let archive = norito::to_bytes(&result).map_err(|_| KagemushaProofError)?;
        if archive.len() > KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4 {
            return Err(KagemushaProofError);
        }
        unsafe { write_kagemusha_archive_bridge(out_result_ptr, out_result_len, &archive) }
    })())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_topup_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_instruction_ptr: *mut *mut c_uchar,
    out_instruction_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        clear_required_output(out_instruction_ptr, out_instruction_len)?;
        let bytes = unsafe {
            read_kagemusha_archive(
                (request_norito_ptr, request_norito_len),
                KAGEMUSHA_TOPUP_MAX_V4,
            )
        }?;
        let request = decode_canonical_kagemusha_archive::<
            offline::KagemushaRecursiveSpendTopUpRequestV4,
        >(&bytes)?;
        request
            .validate_public_binding()
            .map_err(|_| KagemushaProofError)?;
        let instruction = iroha_data_model::isi::offline::TopUpKagemushaRecursiveV4::new(request);
        let archive = norito::to_bytes(&instruction).map_err(|_| KagemushaProofError)?;
        unsafe {
            write_kagemusha_archive_bridge(out_instruction_ptr, out_instruction_len, &archive)
        }
    })())
}

unsafe fn kagemusha_recursive_spend_init_bridge_v4(
    mode: KagemushaArtifactModeV4,
    thread_name: &'static str,
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_init_result_ptr: *mut *mut c_uchar,
    out_init_result_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_init_result_ptr, out_init_result_len);
    let _permit = match try_acquire_kagemusha_heavy_proof_permit_v4() {
        Ok(permit) => permit,
        Err(error) => return error.code(),
    };
    let request_bytes = match unsafe {
        read_kagemusha_archive_bytes_bounded(
            request_norito_ptr,
            request_norito_len,
            KAGEMUSHA_INIT_LOCAL_MAX_V4,
        )
    } {
        Ok(bytes) => Zeroizing::new(bytes),
        Err(error) => return error.code(),
    };
    let mut local = match decode_canonical_kagemusha_archive::<
        KagemushaRecursiveSpendInitLocalRequestV4,
    >(&request_bytes)
    {
        Ok(request) => request,
        Err(error) => return error.code(),
    };
    if local.validate_shape().is_err() {
        local.zeroize();
        return KagemushaProofError.code();
    }
    let installed =
        match require_kagemusha_artifact_binding_v4(mode, &local.request.artifact_binding) {
            Ok(installed) => installed,
            Err(error) => {
                local.zeroize();
                return error.code();
            }
        };
    let anchor = &local.request.topup_anchor;
    if validate_kagemusha_recursive_spend_release_context_v4(
        installed.as_ref(),
        &anchor.chain_id,
        anchor.asset.definition(),
        anchor.asset_scale,
        anchor.finalized_height,
        true,
    )
    .is_err()
        || installed
            .verify_topup_roster_binding(&local.request.topup_finality_roster_artifact)
            .is_err()
    {
        local.zeroize();
        return KagemushaArtifactError.code();
    }
    let result =
        run_kagemusha_recursive_spend_worker_v4(thread_name, KagemushaProofError, move || {
            execute_kagemusha_recursive_spend_init_v4(&local, installed.as_ref())
        });
    match result {
        Ok(result) => {
            let archive = match norito::to_bytes(&result) {
                Ok(archive) => archive,
                Err(_) => return KagemushaProofError.code(),
            };
            bridge_result_to_code(unsafe {
                write_kagemusha_archive_bridge(out_init_result_ptr, out_init_result_len, &archive)
            })
        }
        Err(error) => error.code(),
    }
}

/// ABI-21 initialization boundary using only the authenticated V4 release.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_init_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_init_result_ptr: *mut *mut c_uchar,
    out_init_result_len: *mut c_ulong,
) -> c_int {
    unsafe {
        kagemusha_recursive_spend_init_bridge_v4(
            KagemushaArtifactModeV4::Production,
            "krv4-init",
            request_norito_ptr,
            request_norito_len,
            out_init_result_ptr,
            out_init_result_len,
        )
    }
}

unsafe fn kagemusha_recursive_spend_append_bridge_v4(
    mode: KagemushaArtifactModeV4,
    thread_name: &'static str,
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    recipient_request_norito_ptr: *const c_uchar,
    recipient_request_norito_len: c_ulong,
    verified_at_ms: u64,
    out_split_result_ptr: *mut *mut c_uchar,
    out_split_result_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_split_result_ptr, out_split_result_len);
    let _permit = match try_acquire_kagemusha_heavy_proof_permit_v4() {
        Ok(permit) => permit,
        Err(error) => return error.code(),
    };
    let request_bytes = match unsafe {
        read_kagemusha_archive_bytes_bounded(
            request_norito_ptr,
            request_norito_len,
            KAGEMUSHA_APPEND_LOCAL_MAX_V4,
        )
    } {
        Ok(bytes) => Zeroizing::new(bytes),
        Err(error) => return error.code(),
    };
    let recipient_bytes = match unsafe {
        read_kagemusha_archive_bytes_bounded(
            recipient_request_norito_ptr,
            recipient_request_norito_len,
            KAGEMUSHA_PEER_MAX_V2,
        )
    } {
        Ok(bytes) => bytes,
        Err(error) => return error.code(),
    };
    let mut local = match decode_canonical_kagemusha_archive::<
        KagemushaRecursiveSpendAppendLocalRequestV4,
    >(&request_bytes)
    {
        Ok(request) => request,
        Err(error) => return error.code(),
    };
    let recipient_request = match decode_canonical_kagemusha_archive::<
        KagemushaRecipientPaymentRequestV2,
    >(&recipient_bytes)
    {
        Ok(request) => request,
        Err(error) => {
            local.zeroize();
            return error.code();
        }
    };
    if local
        .validate_for_recipient_request(&recipient_request, verified_at_ms)
        .is_err()
    {
        local.zeroize();
        return KagemushaProofError.code();
    }
    let installed =
        match require_kagemusha_artifact_binding_v4(mode, &local.output_artifact_binding) {
            Ok(installed) => installed,
            Err(error) => {
                local.zeroize();
                return error.code();
            }
        };
    let statement = &local.previous_inputs[0].previous_bundle.statement;
    if validate_kagemusha_recursive_spend_release_context_v4(
        installed.as_ref(),
        &statement.chain_id,
        &statement.asset,
        statement.asset_scale,
        local.block_height,
        true,
    )
    .is_err()
    {
        local.zeroize();
        return KagemushaArtifactError.code();
    }
    let result =
        run_kagemusha_recursive_spend_worker_v4(thread_name, KagemushaProofError, move || {
            execute_kagemusha_recursive_spend_append_v4(
                &local,
                &recipient_request,
                verified_at_ms,
                installed.as_ref(),
            )
        });
    match result {
        Ok(result) => {
            let archive = match norito::to_bytes(&result) {
                Ok(archive) => archive,
                Err(_) => return KagemushaProofError.code(),
            };
            bridge_result_to_code(unsafe {
                write_kagemusha_archive_bridge(out_split_result_ptr, out_split_result_len, &archive)
            })
        }
        Err(error) => error.code(),
    }
}

/// ABI-21 append boundary. It never falls back to the V2/V3 lifecycle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_append_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    recipient_request_norito_ptr: *const c_uchar,
    recipient_request_norito_len: c_ulong,
    verified_at_ms: u64,
    out_split_result_ptr: *mut *mut c_uchar,
    out_split_result_len: *mut c_ulong,
) -> c_int {
    unsafe {
        kagemusha_recursive_spend_append_bridge_v4(
            KagemushaArtifactModeV4::Production,
            "krv4-append",
            request_norito_ptr,
            request_norito_len,
            recipient_request_norito_ptr,
            recipient_request_norito_len,
            verified_at_ms,
            out_split_result_ptr,
            out_split_result_len,
        )
    }
}

unsafe fn kagemusha_recursive_spend_verify_bridge_v4(
    mode: KagemushaArtifactModeV4,
    thread_name: &'static str,
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_result_ptr: *mut *mut c_uchar,
    out_result_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_result_ptr, out_result_len);
    let _permit = match try_acquire_kagemusha_heavy_proof_permit_v4() {
        Ok(permit) => permit,
        Err(error) => return error.code(),
    };
    let request_bytes = match unsafe {
        read_kagemusha_archive_bytes_bounded(
            request_norito_ptr,
            request_norito_len,
            KAGEMUSHA_VERIFY_LOCAL_MAX_V4,
        )
    } {
        Ok(bytes) => bytes,
        Err(error) => return error.code(),
    };
    let local = match decode_canonical_kagemusha_archive::<
        KagemushaRecursiveSpendVerifyLocalRequestV4,
    >(&request_bytes)
    {
        Ok(request) => request,
        Err(error) => return error.code(),
    };
    if local.validate_shape().is_err() {
        return KagemushaProofError.code();
    }
    let request = &local.request;
    let installed = match require_kagemusha_artifact_binding_v4(mode, &request.artifact_binding) {
        Ok(installed) => installed,
        Err(error) => return error.code(),
    };
    let statement = &request.bundle.statement;
    if validate_kagemusha_recursive_spend_release_context_v4(
        installed.as_ref(),
        &statement.chain_id,
        &statement.asset,
        statement.asset_scale,
        request.block_height,
        false,
    )
    .is_err()
        || installed
            .verify_topup_roster_binding(&request.topup_provenance.topup_finality_roster_artifact)
            .is_err()
        || request
            .topup_provenance
            .topup_finality_evidence
            .iter()
            .any(|evidence| {
                evidence.topup_anchor.chain_id != statement.chain_id
                    || evidence.topup_anchor.asset.definition() != &statement.asset
                    || evidence.topup_anchor.asset_scale != statement.asset_scale
                    || validate_kagemusha_recursive_spend_release_context_v4(
                        installed.as_ref(),
                        &evidence.topup_anchor.chain_id,
                        evidence.topup_anchor.asset.definition(),
                        evidence.topup_anchor.asset_scale,
                        evidence.topup_anchor.finalized_height,
                        false,
                    )
                    .is_err()
            })
    {
        return KagemushaArtifactError.code();
    }
    let result =
        run_kagemusha_recursive_spend_worker_v4(thread_name, KagemushaProofError, move || {
            execute_kagemusha_recursive_spend_verify_v4(&local, installed.as_ref())
        });
    match result {
        Ok(result) => {
            let archive = match norito::to_bytes(&result) {
                Ok(archive) => archive,
                Err(_) => return KagemushaProofError.code(),
            };
            bridge_result_to_code(unsafe {
                write_kagemusha_archive_bridge(out_result_ptr, out_result_len, &archive)
            })
        }
        Err(error) => error.code(),
    }
}

/// ABI-21 terminal-verification boundary over the installed V4 verifier set.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_verify_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_result_ptr: *mut *mut c_uchar,
    out_result_len: *mut c_ulong,
) -> c_int {
    unsafe {
        kagemusha_recursive_spend_verify_bridge_v4(
            KagemushaArtifactModeV4::Production,
            "krv4-verify",
            request_norito_ptr,
            request_norito_len,
            out_result_ptr,
            out_result_len,
        )
    }
}

unsafe fn kagemusha_recursive_spend_redeem_bridge_v4(
    mode: KagemushaArtifactModeV4,
    thread_name: &'static str,
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_build_result_ptr: *mut *mut c_uchar,
    out_build_result_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_build_result_ptr, out_build_result_len);
    let _permit = match try_acquire_kagemusha_heavy_proof_permit_v4() {
        Ok(permit) => permit,
        Err(error) => return error.code(),
    };
    let request_bytes = match unsafe {
        read_kagemusha_archive_bytes_bounded(
            request_norito_ptr,
            request_norito_len,
            KAGEMUSHA_REDEEM_LOCAL_MAX_V4,
        )
    } {
        Ok(bytes) => Zeroizing::new(bytes),
        Err(error) => return error.code(),
    };
    let mut local = match decode_canonical_kagemusha_archive::<
        KagemushaRecursiveSpendRedeemLocalRequestV4,
    >(&request_bytes)
    {
        Ok(request) => request,
        Err(error) => return error.code(),
    };
    if local.validate_shape().is_err() {
        local.zeroize();
        return KagemushaProofError.code();
    }
    let installed =
        match require_kagemusha_artifact_binding_v4(mode, &local.bundle.statement.artifact_binding)
        {
            Ok(installed) => installed,
            Err(error) => {
                local.zeroize();
                return error.code();
            }
        };
    if validate_kagemusha_recursive_spend_release_context_v4(
        installed.as_ref(),
        &local.bundle.statement.chain_id,
        &local.bundle.statement.asset,
        local.bundle.statement.asset_scale,
        local.block_height,
        local.change_opening.is_some(),
    )
    .is_err()
    {
        local.zeroize();
        return KagemushaArtifactError.code();
    }
    let result =
        run_kagemusha_recursive_spend_worker_v4(thread_name, KagemushaProofError, move || {
            execute_kagemusha_recursive_spend_redeem_v4(&local, installed.as_ref())
        });
    match result {
        Ok(result) => {
            let archive = match norito::to_bytes(&result) {
                Ok(archive) => archive,
                Err(_) => return KagemushaProofError.code(),
            };
            bridge_result_to_code(unsafe {
                write_kagemusha_archive_bridge(out_build_result_ptr, out_build_result_len, &archive)
            })
        }
        Err(error) => error.code(),
    }
}

/// ABI-21 full-terminal or partial-with-change redemption boundary.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_redeem_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_build_result_ptr: *mut *mut c_uchar,
    out_build_result_len: *mut c_ulong,
) -> c_int {
    unsafe {
        kagemusha_recursive_spend_redeem_bridge_v4(
            KagemushaArtifactModeV4::Production,
            "krv4-redeem",
            request_norito_ptr,
            request_norito_len,
            out_build_result_ptr,
            out_build_result_len,
        )
    }
}

/// Candidate-lab initialization boundary. It differs only in the separately
/// validated candidate registry; proof generation and verification call the
/// same ABI-21 implementation as production.
#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_init_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_init_result_ptr: *mut *mut c_uchar,
    out_init_result_len: *mut c_ulong,
) -> c_int {
    unsafe {
        kagemusha_recursive_spend_init_bridge_v4(
            KagemushaArtifactModeV4::CandidateLab,
            "krv4-lab-init",
            request_norito_ptr,
            request_norito_len,
            out_init_result_ptr,
            out_init_result_len,
        )
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_append_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    recipient_request_norito_ptr: *const c_uchar,
    recipient_request_norito_len: c_ulong,
    verified_at_ms: u64,
    out_split_result_ptr: *mut *mut c_uchar,
    out_split_result_len: *mut c_ulong,
) -> c_int {
    unsafe {
        kagemusha_recursive_spend_append_bridge_v4(
            KagemushaArtifactModeV4::CandidateLab,
            "krv4-lab-app",
            request_norito_ptr,
            request_norito_len,
            recipient_request_norito_ptr,
            recipient_request_norito_len,
            verified_at_ms,
            out_split_result_ptr,
            out_split_result_len,
        )
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_verify_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_result_ptr: *mut *mut c_uchar,
    out_result_len: *mut c_ulong,
) -> c_int {
    unsafe {
        kagemusha_recursive_spend_verify_bridge_v4(
            KagemushaArtifactModeV4::CandidateLab,
            "krv4-lab-ver",
            request_norito_ptr,
            request_norito_len,
            out_result_ptr,
            out_result_len,
        )
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_recursive_spend_candidate_lab_redeem_v4(
    request_norito_ptr: *const c_uchar,
    request_norito_len: c_ulong,
    out_build_result_ptr: *mut *mut c_uchar,
    out_build_result_len: *mut c_ulong,
) -> c_int {
    unsafe {
        kagemusha_recursive_spend_redeem_bridge_v4(
            KagemushaArtifactModeV4::CandidateLab,
            "krv4-lab-red",
            request_norito_ptr,
            request_norito_len,
            out_build_result_ptr,
            out_build_result_len,
        )
    }
}

#[doc = "Zeroize and release a Kagemusha secret buffer returned by the bridge.\n\nOnly pointers returned by a Kagemusha secret-output entrypoint are valid.\nPublic bridge buffers remain owned by [`connect_norito_free`].\n\n# Safety\n\n`ptr_` must be null or the exact payload pointer returned by a Kagemusha\nsecret-output entrypoint, and its allocation must remain live."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_kagemusha_secret_free_buffer(ptr_: *mut c_uchar) {
    if !ptr_.is_null() {
        unsafe {
            if let Some(base) = clear_kagemusha_secret_allocated_buffer(ptr_) {
                free(base as *mut _);
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn connect_norito_free(ptr_: *mut c_uchar) {
    if !ptr_.is_null() {
        unsafe {
            free(ptr_ as *mut _);
        }
    }
}

// Keep large test bodies out of the ordinary library parse path.
#[cfg(test)]
#[path = "cfg_tests/validation_fee_policy_proof_bridge_tests.rs"]
mod validation_fee_policy_proof_bridge_tests;

#[cfg(test)]
#[path = "cfg_tests/detached_transaction_scaffold_tests.rs"]
mod detached_transaction_scaffold_tests;

#[unsafe(no_mangle)]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub extern "C" fn iroha_privacy_free_buffer(ptr_: *mut c_uchar) {
    if !ptr_.is_null() {
        unsafe {
            let base = clear_privacy_allocated_buffer(ptr_);
            free(base as *mut _);
        }
    }
}

#[cfg(test)]
#[path = "cfg_tests/kagemusha_bridge_tests/mod.rs"]
mod kagemusha_bridge_tests;

// ---------------- EnvelopeV1 encode helpers (selected variants) ----------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_envelope_sign_result_ok(
    seq: u64,
    sig_ptr: *const c_uchar,
    sig_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sig_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let sig_bytes = std::slice::from_raw_parts(sig_ptr, sig_len as usize);
        let signature = match proto::WalletSignatureV1::from_ed25519_bytes(sig_bytes) {
            Some(sig) => sig,
            None => return -2,
        };
        let env = proto::EnvelopeV1 {
            seq,
            payload: proto::ConnectPayloadV1::SignResultOk { signature },
        };
        write_framed_envelope(&env, out_ptr, out_len, -3)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_envelope_sign_result_ok_with_alg(
    seq: u64,
    alg_ptr: *const c_char,
    alg_len: c_ulong,
    sig_ptr: *const c_uchar,
    sig_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if sig_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let algorithm = match parse_algorithm_cstr(alg_ptr, alg_len) {
            Ok(a) => a,
            Err(code) => return code,
        };
        let sig_bytes = std::slice::from_raw_parts(sig_ptr, sig_len as usize);
        let signature = match connect_wallet_signature_from_algorithm_bytes(algorithm, sig_bytes) {
            Some(signature) => signature,
            None => return -2,
        };
        let env = proto::EnvelopeV1 {
            seq,
            payload: proto::ConnectPayloadV1::SignResultOk { signature },
        };
        write_framed_envelope(&env, out_ptr, out_len, -3)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_envelope_control_close(
    seq: u64,
    who: c_uchar, // 0=App,1=Wallet
    code: u16,
    reason_ptr: *const c_uchar,
    reason_len: c_ulong,
    retryable: c_uchar, // 0/1
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if reason_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let reason =
            String::from_utf8(std::slice::from_raw_parts(reason_ptr, reason_len as usize).to_vec())
                .map_err(|_| ())
                .unwrap_or_default();
        let who = match who {
            0 => proto::Role::App,
            1 => proto::Role::Wallet,
            _ => return -2,
        };
        let payload = proto::ConnectPayloadV1::Control(proto::ControlAfterKeyV1::Close {
            who,
            code,
            reason,
            retryable: retryable != 0,
        });
        let env = proto::EnvelopeV1 { seq, payload };
        write_framed_envelope(&env, out_ptr, out_len, -4)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_envelope_control_reject(
    seq: u64,
    code: u16,
    code_id_ptr: *const c_uchar,
    code_id_len: c_ulong,
    reason_ptr: *const c_uchar,
    reason_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if code_id_ptr.is_null() || reason_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let code_id = String::from_utf8(
            std::slice::from_raw_parts(code_id_ptr, code_id_len as usize).to_vec(),
        )
        .map_err(|_| ())
        .unwrap_or_default();
        let reason =
            String::from_utf8(std::slice::from_raw_parts(reason_ptr, reason_len as usize).to_vec())
                .map_err(|_| ())
                .unwrap_or_default();
        let payload = proto::ConnectPayloadV1::Control(proto::ControlAfterKeyV1::Reject {
            code,
            code_id,
            reason,
        });
        let env = proto::EnvelopeV1 { seq, payload };
        write_framed_envelope(&env, out_ptr, out_len, -3)
    }
}

// ---------------- EnvelopeV1 decode helpers (selected variants) ----------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_envelope_kind(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_seq: *mut u64,
    out_kind: *mut u16,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_seq.is_null() || out_kind.is_null() {
            return -1;
        }
        let env = match decode_envelope_input(inp_ptr, inp_len) {
            Ok(envelope) => envelope,
            Err(code) => return code,
        };
        *out_seq = env.seq;
        let kind = match env.payload {
            proto::ConnectPayloadV1::SignRequestTx { .. } => 1,
            proto::ConnectPayloadV1::Control(proto::ControlAfterKeyV1::Close { .. }) => 2,
            proto::ConnectPayloadV1::Control(proto::ControlAfterKeyV1::Reject { .. }) => 3,
            proto::ConnectPayloadV1::SignResultOk { .. } => 4,
            proto::ConnectPayloadV1::SignRequestRaw { .. } => 5,
            proto::ConnectPayloadV1::SignResultErr { .. } => 6,
            proto::ConnectPayloadV1::DisplayRequest { .. } => 7,
        };
        *out_kind = kind;
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_envelope_json(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let env = match decode_envelope_input(inp_ptr, inp_len) {
            Ok(envelope) => envelope,
            Err(code) => return code,
        };
        let payload_json = match env.payload {
            proto::ConnectPayloadV1::SignRequestTx { tx_bytes } => {
                let s = b64_encode(&tx_bytes);
                json_object([(
                    "SignRequestTx",
                    json_object([("tx_bytes_b64", ::norito::json!(s))]),
                )])
            }
            proto::ConnectPayloadV1::SignRequestRaw { domain_tag, bytes } => {
                let s = b64_encode(&bytes);
                json_object([(
                    "SignRequestRaw",
                    json_object([
                        ("domain_tag", ::norito::json!(domain_tag)),
                        ("bytes_b64", ::norito::json!(s)),
                    ]),
                )])
            }
            proto::ConnectPayloadV1::SignResultOk { signature } => {
                let alg = signature.algorithm.as_static_str();
                let s = b64_encode(signature.bytes());
                json_object([(
                    "SignResultOk",
                    json_object([
                        ("algorithm", ::norito::json!(alg)),
                        ("signature_b64", ::norito::json!(s)),
                    ]),
                )])
            }
            proto::ConnectPayloadV1::SignResultErr { code, message } => json_object([(
                "SignResultErr",
                json_object([
                    ("code", ::norito::json!(code)),
                    ("message", ::norito::json!(message.clone())),
                ]),
            )]),
            proto::ConnectPayloadV1::DisplayRequest { title, body } => json_object([(
                "DisplayRequest",
                json_object([
                    ("title", ::norito::json!(title.clone())),
                    ("body", ::norito::json!(body.clone())),
                ]),
            )]),
            proto::ConnectPayloadV1::Control(proto::ControlAfterKeyV1::Close {
                who,
                code,
                reason,
                retryable,
            }) => {
                let who_label = match who {
                    proto::Role::App => "App",
                    proto::Role::Wallet => "Wallet",
                };
                json_object([(
                    "Control",
                    json_object([(
                        "Close",
                        json_object([
                            ("who", ::norito::json!(who_label)),
                            ("code", ::norito::json!(code)),
                            ("reason", ::norito::json!(reason.clone())),
                            ("retryable", ::norito::json!(retryable)),
                        ]),
                    )]),
                )])
            }
            proto::ConnectPayloadV1::Control(proto::ControlAfterKeyV1::Reject {
                code,
                code_id,
                reason,
            }) => json_object([(
                "Control",
                json_object([(
                    "Reject",
                    json_object([
                        ("code", ::norito::json!(code)),
                        ("code_id", ::norito::json!(code_id)),
                        ("reason", ::norito::json!(reason.clone())),
                    ]),
                )]),
            )]),
        };
        let obj = json_object([("seq", ::norito::json!(env.seq)), ("payload", payload_json)]);
        write_json_value_bridge(&obj, out_ptr, out_len, -3, -4)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_envelope_sign_result_alg(
    inp_ptr: *const c_uchar,
    inp_len: c_ulong,
    out_alg_ptr: *mut *mut c_char,
    out_alg_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if inp_ptr.is_null() || out_alg_ptr.is_null() || out_alg_len.is_null() {
            return -1;
        }
        let env = match decode_envelope_input(inp_ptr, inp_len) {
            Ok(envelope) => envelope,
            Err(code) => return code,
        };
        let alg_str = match env.payload {
            proto::ConnectPayloadV1::SignResultOk { signature } => {
                signature.algorithm.as_static_str()
            }
            _ => return -3,
        };
        let bytes = alg_str.as_bytes();
        let len = bytes.len();
        let mem = malloc(len);
        if mem.is_null() {
            return -4;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), mem as *mut u8, len);
        *out_alg_ptr = mem as *mut c_char;
        *out_alg_len = len as c_ulong;
        0
    }
}

// Additional envelope encoders for parity

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_envelope_sign_request_tx(
    seq: u64,
    tx_ptr: *const c_uchar,
    tx_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if tx_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let tx = std::slice::from_raw_parts(tx_ptr, tx_len as usize).to_vec();
        let env = proto::EnvelopeV1 {
            seq,
            payload: proto::ConnectPayloadV1::SignRequestTx { tx_bytes: tx },
        };
        write_framed_envelope(&env, out_ptr, out_len, -3)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_envelope_sign_request_raw(
    seq: u64,
    tag_ptr: *const c_uchar,
    tag_len: c_ulong,
    bytes_ptr: *const c_uchar,
    bytes_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if tag_ptr.is_null() || bytes_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let domain_tag =
            String::from_utf8(std::slice::from_raw_parts(tag_ptr, tag_len as usize).to_vec())
                .map_err(|_| ())
                .unwrap_or_default();
        let bytes = std::slice::from_raw_parts(bytes_ptr, bytes_len as usize).to_vec();
        let env = proto::EnvelopeV1 {
            seq,
            payload: proto::ConnectPayloadV1::SignRequestRaw { domain_tag, bytes },
        };
        write_framed_envelope(&env, out_ptr, out_len, -3)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_envelope_sign_result_err(
    seq: u64,
    code_ptr: *const c_uchar,
    code_len: c_ulong,
    msg_ptr: *const c_uchar,
    msg_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if code_ptr.is_null() || msg_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
            return -1;
        }
        let code =
            String::from_utf8(std::slice::from_raw_parts(code_ptr, code_len as usize).to_vec())
                .map_err(|_| ())
                .unwrap_or_default();
        let message =
            String::from_utf8(std::slice::from_raw_parts(msg_ptr, msg_len as usize).to_vec())
                .map_err(|_| ())
                .unwrap_or_default();
        let env = proto::EnvelopeV1 {
            seq,
            payload: proto::ConnectPayloadV1::SignResultErr { code, message },
        };
        write_framed_envelope(&env, out_ptr, out_len, -3)
    }
}

// Every legacy transaction encoder is the Ed25519 specialization of its
// algorithm-selecting ABI twin. Only operation-specific inputs are listed at
// each call site; the common transaction and output ABI is generated once.
macro_rules! ed25519_forward_export {
    (
        $(#[$attribute:meta])*
        fn $name:ident(
            $($operation:ident: $operation_type:ty,)*
        ) => $algorithm_export:ident;
    ) => {
        $(#[$attribute])*
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(
            chain_ptr: *const c_char,
            chain_len: c_ulong,
            authority_ptr: *const c_char,
            authority_len: c_ulong,
            creation_time_ms: u64,
            ttl_ms: u64,
            ttl_present: c_uchar,
            $($operation: $operation_type,)*
            fee_payment_json_ptr: *const c_uchar,
            fee_payment_json_len: c_ulong,
            private_key_ptr: *const c_uchar,
            private_key_len: c_ulong,
            out_signed_ptr: *mut *mut c_uchar,
            out_signed_len: *mut c_ulong,
            out_hash_ptr: *mut c_uchar,
            out_hash_len: c_ulong,
        ) -> c_int {
            unsafe {
                $algorithm_export(
                    chain_ptr,
                    chain_len,
                    authority_ptr,
                    authority_len,
                    creation_time_ms,
                    ttl_ms,
                    ttl_present,
                    $($operation,)*
                    fee_payment_json_ptr,
                    fee_payment_json_len,
                    private_key_ptr,
                    private_key_len,
                    Algorithm::Ed25519 as u8,
                    out_signed_ptr,
                    out_signed_len,
                    out_hash_ptr,
                    out_hash_len,
                )
            }
        }
    };
}

// Algorithm-selecting transaction encoders share the same ABI frame. Keeping
// those parameter types here avoids reparsing the frame for every operation;
// each invocation retains its exported name and operation-specific inputs.
macro_rules! signed_algorithm_export {
    (
        $(#[$attribute:meta])*
        $visibility:vis unsafe extern "C" fn $name:ident(
            common [
                $chain_ptr:ident $chain_len:ident $authority_ptr:ident $authority_len:ident
                $creation_time_ms:ident $ttl_ms:ident $ttl_present:ident
                $fee_payment_json_ptr:ident $fee_payment_json_len:ident
                $private_key_ptr:ident $private_key_len:ident $algorithm_code:ident
                $out_signed_ptr:ident $out_signed_len:ident $out_hash_ptr:ident $out_hash_len:ident
            ]
            $($operation:ident: $operation_type:ty,)*
        ) => $body:block
    ) => {
        $(#[$attribute])*
        $visibility unsafe extern "C" fn $name(
            $chain_ptr: *const c_char,
            $chain_len: c_ulong,
            $authority_ptr: *const c_char,
            $authority_len: c_ulong,
            $creation_time_ms: u64,
            $ttl_ms: u64,
            $ttl_present: c_uchar,
            $($operation: $operation_type,)*
            $fee_payment_json_ptr: *const c_uchar,
            $fee_payment_json_len: c_ulong,
            $private_key_ptr: *const c_uchar,
            $private_key_len: c_ulong,
            $algorithm_code: u8,
            $out_signed_ptr: *mut *mut c_uchar,
            $out_signed_len: *mut c_ulong,
            $out_hash_ptr: *mut c_uchar,
            $out_hash_len: c_ulong,
        ) -> c_int $body
    };
}

ed25519_forward_export! {
    fn connect_norito_encode_transfer_signed_transaction(
        nonce: u32,
        nonce_present: c_uchar,
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        quantity_ptr: *const c_char,
        quantity_len: c_ulong,
        destination_ptr: *const c_char,
        destination_len: c_ulong,
    ) => connect_norito_encode_transfer_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_transfer_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        nonce: u32,
        nonce_present: c_uchar,
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        quantity_ptr: *const c_char,
        quantity_len: c_ulong,
        destination_ptr: *const c_char,
        destination_len: c_ulong,
    ) => {
    unsafe {
        encode_asset_operation_signed_transaction(
            AssetTransactionOperation::Transfer,
            AssetInputPointers {
                chain: (chain_ptr, chain_len),
                authority: (authority_ptr, authority_len),
                asset_definition: (asset_definition_ptr, asset_definition_len),
                quantity: (quantity_ptr, quantity_len),
                destination: (destination_ptr, destination_len),
                creation_time_ms,
                ttl: (ttl_ms, ttl_present),
                nonce: (nonce, nonce_present),
                fee_payment: (fee_payment_json_ptr, fee_payment_json_len),
                private_key: (private_key_ptr, private_key_len),
                algorithm_code,
                signed_output: (out_signed_ptr, out_signed_len),
                hash_output: (out_hash_ptr, out_hash_len),
            },
        )
    }
}
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_encode_transfer_instruction_box(
    authority_ptr: *const c_char,
    authority_len: c_ulong,
    asset_definition_ptr: *const c_char,
    asset_definition_len: c_ulong,
    quantity_ptr: *const c_char,
    quantity_len: c_ulong,
    destination_ptr: *const c_char,
    destination_len: c_ulong,
    out_instruction_ptr: *mut *mut c_uchar,
    out_instruction_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| {
        if out_instruction_ptr.is_null() || out_instruction_len.is_null() {
            return Err(NullPointerError);
        }

        let authority =
            parse_account_id(unsafe { read_string_bridge(authority_ptr, authority_len) }?)?;
        let asset_definition =
            unsafe { read_string_bridge(asset_definition_ptr, asset_definition_len) }?;
        let quantity =
            parse_public_quantity(unsafe { read_string_bridge(quantity_ptr, quantity_len) }?)?;
        let destination =
            parse_destination(unsafe { read_string_bridge(destination_ptr, destination_len) }?)?;
        let (asset_definition, asset_scope) =
            parse_asset_definition_with_balance_scope(asset_definition)?;
        let asset_id = AssetId::with_scope(asset_definition, authority, asset_scope);
        let instruction =
            InstructionBox::from(Transfer::asset_quantity(asset_id, quantity, destination));
        let instruction_bytes =
            norito::core::to_bytes(&instruction).map_err(|_| BridgeError::JsonSerialize)?;

        unsafe { write_bytes_bridge(out_instruction_ptr, out_instruction_len, &instruction_bytes) }
    })())
}

ed25519_forward_export! {
    fn connect_norito_encode_shield_signed_transaction(
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        from_ptr: *const c_char,
        from_len: c_ulong,
        amount_ptr: *const c_char,
        amount_len: c_ulong,
        note_commitment_ptr: *const c_uchar,
        note_commitment_len: c_ulong,
        payload_ephemeral_ptr: *const c_uchar,
        payload_ephemeral_len: c_ulong,
        payload_nonce_ptr: *const c_uchar,
        payload_nonce_len: c_ulong,
        payload_ciphertext_ptr: *const c_uchar,
        payload_ciphertext_len: c_ulong,
    ) => connect_norito_encode_shield_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_shield_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        from_ptr: *const c_char,
        from_len: c_ulong,
        amount_ptr: *const c_char,
        amount_len: c_ulong,
        note_commitment_ptr: *const c_uchar,
        note_commitment_len: c_ulong,
        payload_ephemeral_ptr: *const c_uchar,
        payload_ephemeral_len: c_ulong,
        payload_nonce_ptr: *const c_uchar,
        payload_nonce_len: c_ulong,
        payload_ciphertext_ptr: *const c_uchar,
        payload_ciphertext_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        if out_signed_ptr.is_null() || out_signed_len.is_null() || out_hash_ptr.is_null() {
            return Err(NullPointerError);
        }
        let algorithm = parse_algorithm_code(algorithm_code)?;
        let inputs = unsafe {
            gather_shield_tx_inputs(
                ShieldInputPointers {
                    chain: (chain_ptr, chain_len),
                    authority: (authority_ptr, authority_len),
                    asset_definition: (asset_definition_ptr, asset_definition_len),
                    source: (from_ptr, from_len),
                    amount: (amount_ptr, amount_len),
                    ttl: (ttl_ms, ttl_present),
                    private_key: (private_key_ptr, private_key_len),
                },
                algorithm,
            )?
        };

        if payload_ciphertext_len > u32::MAX as c_ulong {
            return Err(BridgeError::ConfidentialPayload);
        }

        let note_commitment = unsafe {
            read_fixed_array::<32>(
                note_commitment_ptr,
                note_commitment_len,
                BridgeError::InvalidNoteCommitment,
            )?
        };
        let ephemeral = unsafe {
            read_fixed_array::<32>(
                payload_ephemeral_ptr,
                payload_ephemeral_len,
                BridgeError::ConfidentialPayload,
            )?
        };
        let nonce = unsafe {
            read_fixed_array::<24>(
                payload_nonce_ptr,
                payload_nonce_len,
                BridgeError::ConfidentialPayload,
            )?
        };
        let ciphertext = unsafe { read_vec_bytes(payload_ciphertext_ptr, payload_ciphertext_len)? };
        let payload = build_confidential_encrypted_payload(ephemeral, nonce, ciphertext)?;

        let ShieldTxInputs {
            chain_id,
            authority,
            asset_definition,
            from_account,
            amount,
            ttl,
            private_key,
        } = inputs;

        let instruction = zk::Shield::new(
            asset_definition,
            from_account,
            amount,
            note_commitment,
            payload,
        );
        SignedInstructionBridge {
            chain_id,
            authority,
            creation_time_ms,
            ttl,
            fee_payment: unsafe {
                parse_fee_payment_intent_bridge(fee_payment_json_ptr, fee_payment_json_len)?
            },
            private_key,
            signed_output: (out_signed_ptr, out_signed_len),
            hash_output: (out_hash_ptr, out_hash_len),
        }
        .encode_executable(None, Executable::from([InstructionBox::from(instruction)]))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_unshield_signed_transaction(
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        destination_ptr: *const c_char,
        destination_len: c_ulong,
        amount_ptr: *const c_char,
        amount_len: c_ulong,
        inputs_ptr: *const c_uchar,
        inputs_len: c_ulong,
        proof_json_ptr: *const c_char,
        proof_json_len: c_ulong,
        root_hint_ptr: *const c_uchar,
        root_hint_len: c_ulong,
    ) => connect_norito_encode_unshield_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_unshield_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        destination_ptr: *const c_char,
        destination_len: c_ulong,
        public_amount_ptr: *const c_char,
        public_amount_len: c_ulong,
        inputs_ptr: *const c_uchar,
        inputs_len: c_ulong,
        proof_json_ptr: *const c_char,
        proof_json_len: c_ulong,
        root_hint_ptr: *const c_uchar,
        root_hint_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        if out_signed_ptr.is_null() || out_signed_len.is_null() || out_hash_ptr.is_null() {
            return Err(NullPointerError);
        }
        let algorithm = parse_algorithm_code(algorithm_code)?;
        let inputs = unsafe {
            gather_unshield_tx_inputs(
                UnshieldInputPointers {
                    chain: (chain_ptr, chain_len),
                    authority: (authority_ptr, authority_len),
                    asset_definition: (asset_definition_ptr, asset_definition_len),
                    destination: (destination_ptr, destination_len),
                    amount: (public_amount_ptr, public_amount_len),
                    inputs: (inputs_ptr, inputs_len),
                    proof_json: (proof_json_ptr, proof_json_len),
                    root_hint: (root_hint_ptr, root_hint_len),
                    ttl: (ttl_ms, ttl_present),
                    private_key: (private_key_ptr, private_key_len),
                },
                algorithm,
            )?
        };

        let UnshieldTxInputs {
            chain_id,
            authority,
            asset_definition,
            destination,
            amount,
            inputs,
            proof,
            root_hint,
            ttl,
            private_key,
        } = inputs;

        let instruction = zk::Unshield::new(
            asset_definition,
            destination,
            amount,
            inputs,
            proof,
            root_hint,
        );
        SignedInstructionBridge {
            chain_id,
            authority,
            creation_time_ms,
            ttl,
            fee_payment: unsafe {
                parse_fee_payment_intent_bridge(fee_payment_json_ptr, fee_payment_json_len)?
            },
            private_key,
            signed_output: (out_signed_ptr, out_signed_len),
            hash_output: (out_hash_ptr, out_hash_len),
        }
        .encode_executable(None, Executable::from([InstructionBox::from(instruction)]))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_zk_transfer_signed_transaction(
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        inputs_ptr: *const c_uchar,
        inputs_len: c_ulong,
        outputs_ptr: *const c_uchar,
        outputs_len: c_ulong,
        proof_json_ptr: *const c_char,
        proof_json_len: c_ulong,
        root_hint_ptr: *const c_uchar,
        root_hint_len: c_ulong,
    ) => connect_norito_encode_zk_transfer_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_zk_transfer_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        inputs_ptr: *const c_uchar,
        inputs_len: c_ulong,
        outputs_ptr: *const c_uchar,
        outputs_len: c_ulong,
        proof_json_ptr: *const c_char,
        proof_json_len: c_ulong,
        root_hint_ptr: *const c_uchar,
        root_hint_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        if out_signed_ptr.is_null() || out_signed_len.is_null() || out_hash_ptr.is_null() {
            return Err(NullPointerError);
        }
        let algorithm = parse_algorithm_code(algorithm_code)?;
        let inputs = unsafe {
            gather_zk_transfer_tx_inputs(
                ZkTransferInputPointers {
                    chain: (chain_ptr, chain_len),
                    authority: (authority_ptr, authority_len),
                    asset_definition: (asset_definition_ptr, asset_definition_len),
                    inputs: (inputs_ptr, inputs_len),
                    outputs: (outputs_ptr, outputs_len),
                    proof_json: (proof_json_ptr, proof_json_len),
                    root_hint: (root_hint_ptr, root_hint_len),
                    ttl: (ttl_ms, ttl_present),
                    private_key: (private_key_ptr, private_key_len),
                },
                algorithm,
            )?
        };

        let ZkTransferTxInputs {
            chain_id,
            authority,
            asset_definition,
            inputs: nullifiers,
            outputs,
            proof,
            root_hint,
            ttl,
            private_key,
        } = inputs;

        let instruction =
            zk::ZkTransfer::new(asset_definition, nullifiers, outputs, proof, root_hint);
        SignedInstructionBridge {
            chain_id,
            authority,
            creation_time_ms,
            ttl,
            fee_payment: unsafe {
                parse_fee_payment_intent_bridge(fee_payment_json_ptr, fee_payment_json_len)?
            },
            private_key,
            signed_output: (out_signed_ptr, out_signed_len),
            hash_output: (out_hash_ptr, out_hash_len),
        }
        .encode_executable(None, Executable::from([InstructionBox::from(instruction)]))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_register_zk_asset_signed_transaction(
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        mode_code: u8,
        allow_shield: c_uchar,
        allow_unshield: c_uchar,
        vk_transfer_ptr: *const c_char,
        vk_transfer_len: c_ulong,
        vk_transfer_present: c_uchar,
        vk_unshield_ptr: *const c_char,
        vk_unshield_len: c_ulong,
        vk_unshield_present: c_uchar,
        vk_shield_ptr: *const c_char,
        vk_shield_len: c_ulong,
        vk_shield_present: c_uchar,
    ) => connect_norito_encode_register_zk_asset_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_register_zk_asset_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        mode_code: u8,
        allow_shield: c_uchar,
        allow_unshield: c_uchar,
        vk_transfer_ptr: *const c_char,
        vk_transfer_len: c_ulong,
        vk_transfer_present: c_uchar,
        vk_unshield_ptr: *const c_char,
        vk_unshield_len: c_ulong,
        vk_unshield_present: c_uchar,
        vk_shield_ptr: *const c_char,
        vk_shield_len: c_ulong,
        vk_shield_present: c_uchar,
    ) => {
    bridge_result_to_code((|| {
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let asset_definition_str =
            unsafe { read_string_bridge(asset_definition_ptr, asset_definition_len) }?;
        let asset_definition = parse_asset_definition(asset_definition_str)?;
        let mode = parse_zk_asset_mode(mode_code)?;
        let vk_transfer = unsafe {
            parse_optional_verifying_key_id(vk_transfer_ptr, vk_transfer_len, vk_transfer_present)
        }?;
        let vk_unshield = unsafe {
            parse_optional_verifying_key_id(vk_unshield_ptr, vk_unshield_len, vk_unshield_present)
        }?;
        let vk_shield = unsafe {
            parse_optional_verifying_key_id(vk_shield_ptr, vk_shield_len, vk_shield_present)
        }?;
        let allow_shield = allow_shield != 0;
        let allow_unshield = allow_unshield != 0;
        let register = zk::RegisterZkAsset::new(
            asset_definition,
            mode,
            allow_shield,
            allow_unshield,
            vk_transfer,
            vk_unshield,
            vk_shield,
        );
        transaction.encode_instruction(InstructionBox::from(register))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_set_key_value_signed_transaction(
        target_kind: u8,
        object_ptr: *const c_char,
        object_len: c_ulong,
        key_ptr: *const c_char,
        key_len: c_ulong,
        value_ptr: *const c_uchar,
        value_len: c_ulong,
    ) => connect_norito_encode_set_key_value_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_set_key_value_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        target_kind: u8,
        object_ptr: *const c_char,
        object_len: c_ulong,
        key_ptr: *const c_char,
        key_len: c_ulong,
        value_ptr: *const c_uchar,
        value_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        if value_ptr.is_null() {
            return Err(NullPointerError);
        }
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let object_str = unsafe { read_string_bridge(object_ptr, object_len) }?;
        let key_str = unsafe { read_string_bridge(key_ptr, key_len) }?;
        let value_slice = unsafe { slice::from_raw_parts(value_ptr, value_len as usize) };
        let target = parse_metadata_target(target_kind, object_str)?;
        let key = parse_name(key_str)?;
        let value = parse_json_value(value_slice)?;
        let instruction = build_set_metadata_instruction(target, key, value);
        transaction.encode_instruction(instruction)
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_remove_key_value_signed_transaction(
        target_kind: u8,
        object_ptr: *const c_char,
        object_len: c_ulong,
        key_ptr: *const c_char,
        key_len: c_ulong,
    ) => connect_norito_encode_remove_key_value_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_remove_key_value_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        target_kind: u8,
        object_ptr: *const c_char,
        object_len: c_ulong,
        key_ptr: *const c_char,
        key_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let object_str = unsafe { read_string_bridge(object_ptr, object_len) }?;
        let key_str = unsafe { read_string_bridge(key_ptr, key_len) }?;
        let target = parse_metadata_target(target_kind, object_str)?;
        let key = parse_name(key_str)?;
        let instruction = build_remove_metadata_instruction(target, key);
        transaction.encode_instruction(instruction)
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_governance_propose_deploy_signed_transaction(
        contract_address_ptr: *const c_char,
        contract_address_len: c_ulong,
        code_hash_ptr: *const c_char,
        code_hash_len: c_ulong,
        abi_hash_ptr: *const c_char,
        abi_hash_len: c_ulong,
        abi_version_ptr: *const c_char,
        abi_version_len: c_ulong,
        window_lower: u64,
        window_upper: u64,
        window_present: c_uchar,
        mode_code: u8,
        mode_present: c_uchar,
    ) => connect_norito_encode_governance_propose_deploy_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_governance_propose_deploy_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        contract_address_ptr: *const c_char,
        contract_address_len: c_ulong,
        code_hash_ptr: *const c_char,
        code_hash_len: c_ulong,
        abi_hash_ptr: *const c_char,
        abi_hash_len: c_ulong,
        abi_version_ptr: *const c_char,
        abi_version_len: c_ulong,
        window_lower: u64,
        window_upper: u64,
        window_present: c_uchar,
        mode_code: u8,
        mode_present: c_uchar,
    ) => {
    bridge_result_to_code((|| {
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let contract_address_raw =
            unsafe { read_string_bridge(contract_address_ptr, contract_address_len) }?;
        let code_hash_raw = unsafe { read_string_bridge(code_hash_ptr, code_hash_len) }?;
        let abi_hash_raw = unsafe { read_string_bridge(abi_hash_ptr, abi_hash_len) }?;
        let abi_version = unsafe { read_string_bridge(abi_version_ptr, abi_version_len) }?;
        let contract_address = contract_address_raw
            .parse()
            .map_err(|_| GovernanceError)?;
        let code_hash_arr = parse_hex_32(&code_hash_raw)?;
        let abi_hash_arr = parse_hex_32(&abi_hash_raw)?;
        let code_hash_hex = hex::encode(code_hash_arr);
        let abi_hash_hex = hex::encode(abi_hash_arr);
        let window = if window_present != 0 {
            Some(AtWindow {
                lower: window_lower,
                upper: window_upper,
            })
        } else {
            None
        };
        let mode = if mode_present != 0 {
            Some(parse_voting_mode(mode_code)?)
        } else {
            None
        };
        let key_pair = KeyPair::from(transaction.private_key.clone());
        let manifest = ContractManifest {
            seiyaku_name: None,
            code_hash: Some(Hash::prehashed(code_hash_arr)),
            abi_hash: Some(Hash::prehashed(abi_hash_arr)),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_codes: None,
            provenance: None,
        }
        .try_signed(&key_pair)
        .map_err(|_| GovernanceError)?;
        let manifest_provenance = manifest.provenance.clone().ok_or(GovernanceError)?;

        let proposal = ProposeDeployContract {
            contract_address,
            code_hash_hex,
            abi_hash_hex,
            abi_version,
            window,
            mode,
            manifest_provenance: Some(manifest_provenance),
        };
        transaction.encode_instruction(InstructionBox::from(proposal))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_governance_cast_plain_ballot_signed_transaction(
        referendum_id_ptr: *const c_char,
        referendum_id_len: c_ulong,
        owner_ptr: *const c_char,
        owner_len: c_ulong,
        amount_ptr: *const c_char,
        amount_len: c_ulong,
        duration_blocks: u64,
        direction: u8,
    ) => connect_norito_encode_governance_cast_plain_ballot_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_governance_cast_plain_ballot_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        referendum_id_ptr: *const c_char,
        referendum_id_len: c_ulong,
        owner_ptr: *const c_char,
        owner_len: c_ulong,
        amount_ptr: *const c_char,
        amount_len: c_ulong,
        duration_blocks: u64,
        direction: u8,
    ) => {
    bridge_result_to_code((|| {
        if direction > 2 {
            return Err(GovernanceError);
        }
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let referendum_id = unsafe { read_string_bridge(referendum_id_ptr, referendum_id_len) }?;
        let owner_str = unsafe { read_string_bridge(owner_ptr, owner_len) }?;
        let amount_str = unsafe { read_string_bridge(amount_ptr, amount_len) }?;
        let owner = parse_account_id(owner_str)?;
        let amount = parse_public_quantity(amount_str)?;
        let ballot = CastPlainBallot {
            referendum_id,
            owner,
            amount,
            duration_blocks,
            direction,
        };
        transaction.encode_instruction(InstructionBox::from(ballot))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_governance_cast_zk_ballot_signed_transaction(
        election_id_ptr: *const c_char,
        election_id_len: c_ulong,
        proof_b64_ptr: *const c_char,
        proof_b64_len: c_ulong,
        public_inputs_ptr: *const c_uchar,
        public_inputs_len: c_ulong,
    ) => connect_norito_encode_governance_cast_zk_ballot_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_governance_cast_zk_ballot_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        election_id_ptr: *const c_char,
        election_id_len: c_ulong,
        proof_b64_ptr: *const c_char,
        proof_b64_len: c_ulong,
        public_inputs_ptr: *const c_uchar,
        public_inputs_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        if public_inputs_ptr.is_null() {
            return Err(NullPointerError);
        }
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let election_id = unsafe { read_string_bridge(election_id_ptr, election_id_len) }?;
        let proof_raw = unsafe { read_string_bridge(proof_b64_ptr, proof_b64_len) }?;
        let inputs_slice =
            unsafe { slice::from_raw_parts(public_inputs_ptr, public_inputs_len as usize) };
        let proof_bytes = b64gp::STANDARD
            .decode(proof_raw)
            .map_err(|_| GovernanceError)?;
        let proof_b64 = b64gp::STANDARD.encode(proof_bytes);
        let mut public_inputs_value: norito::json::Value =
            norito::json::from_slice(inputs_slice).map_err(|_| GovernanceError)?;
        normalize_zk_ballot_public_inputs(&mut public_inputs_value)?;
        let public_inputs_json =
            norito::json::to_string(&public_inputs_value).map_err(|_| GovernanceError)?;
        let ballot = CastZkBallot {
            election_id,
            proof_b64,
            public_inputs_json,
        };
        transaction.encode_instruction(InstructionBox::from(ballot))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_governance_enact_referendum_signed_transaction(
        referendum_id_ptr: *const c_char,
        referendum_id_len: c_ulong,
        preimage_hash_ptr: *const c_char,
        preimage_hash_len: c_ulong,
        window_lower: u64,
        window_upper: u64,
    ) => connect_norito_encode_governance_enact_referendum_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_governance_enact_referendum_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        referendum_id_ptr: *const c_char,
        referendum_id_len: c_ulong,
        preimage_hash_ptr: *const c_char,
        preimage_hash_len: c_ulong,
        window_lower: u64,
        window_upper: u64,
    ) => {
    bridge_result_to_code((|| {
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let referendum_hex = unsafe { read_string_bridge(referendum_id_ptr, referendum_id_len) }?;
        let preimage_hex = unsafe { read_string_bridge(preimage_hash_ptr, preimage_hash_len) }?;
        let referendum_id = parse_hex_32(&referendum_hex)?;
        let preimage_hash = parse_hex_32(&preimage_hex)?;
        let at_window = AtWindow {
            lower: window_lower,
            upper: window_upper,
        };
        let enact = EnactReferendum {
            referendum_id,
            preimage_hash,
            at_window,
        };
        transaction.encode_instruction(InstructionBox::from(enact))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_governance_finalize_referendum_signed_transaction(
        referendum_id_ptr: *const c_char,
        referendum_id_len: c_ulong,
        proposal_id_ptr: *const c_char,
        proposal_id_len: c_ulong,
    ) => connect_norito_encode_governance_finalize_referendum_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_governance_finalize_referendum_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        referendum_id_ptr: *const c_char,
        referendum_id_len: c_ulong,
        proposal_id_ptr: *const c_char,
        proposal_id_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let referendum_id = unsafe { read_string_bridge(referendum_id_ptr, referendum_id_len) }?;
        let proposal_hex = unsafe { read_string_bridge(proposal_id_ptr, proposal_id_len) }?;
        let proposal_id = parse_hex_32(&proposal_hex)?;
        let finalize = FinalizeReferendum {
            referendum_id,
            proposal_id,
        };
        transaction.encode_instruction(InstructionBox::from(finalize))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_governance_persist_council_signed_transaction(
        epoch: u64,
        members_json_ptr: *const c_uchar,
        members_json_len: c_ulong,
    ) => connect_norito_encode_governance_persist_council_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_governance_persist_council_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        epoch: u64,
        members_json_ptr: *const c_uchar,
        members_json_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        if members_json_ptr.is_null() {
            return Err(NullPointerError);
        }
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let members_slice =
            unsafe { slice::from_raw_parts(members_json_ptr, members_json_len as usize) };
        let members = parse_account_list(members_slice)?;
        let persist = PersistCouncilForEpoch {
            epoch,
            members,
            alternates: Vec::new(),
        };
        transaction.encode_instruction(InstructionBox::from(persist))
    })())

}
}

const SECP256K1_PRIVATE_LEN: usize = 32;
const SECP256K1_PUBLIC_LEN: usize = 33;
const SECP256K1_SIGNATURE_LEN: usize = 64;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_secp256k1_public_key(
    private_ptr: *const c_uchar,
    private_len: c_ulong,
    out_public_ptr: *mut c_uchar,
    out_public_len: c_ulong,
) -> c_int {
    if private_ptr.is_null() || out_public_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if private_len != SECP256K1_PRIVATE_LEN as c_ulong {
        return ERR_SECP_PARSE;
    }
    let private_bytes = unsafe { slice::from_raw_parts(private_ptr, private_len as usize) };
    let private_key = match EcdsaSecp256k1Sha256::parse_private_key(private_bytes) {
        Ok(key) => key,
        Err(_) => return ERR_SECP_PARSE,
    };
    let encoded = private_key.public_key().to_sec1_bytes();
    let encoded_bytes = encoded.as_ref();
    if encoded_bytes.len() != SECP256K1_PUBLIC_LEN
        || out_public_len < encoded_bytes.len() as c_ulong
    {
        return ERR_BUFFER_TOO_SMALL;
    }
    unsafe {
        ptr::copy_nonoverlapping(encoded_bytes.as_ptr(), out_public_ptr, encoded_bytes.len());
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_secp256k1_sign(
    private_ptr: *const c_uchar,
    private_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    out_signature_ptr: *mut c_uchar,
    out_signature_len: c_ulong,
) -> c_int {
    if private_ptr.is_null() || message_ptr.is_null() || out_signature_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if private_len != SECP256K1_PRIVATE_LEN as c_ulong {
        return ERR_SECP_PARSE;
    }
    let private_bytes = unsafe { slice::from_raw_parts(private_ptr, private_len as usize) };
    let message = unsafe { slice::from_raw_parts(message_ptr, message_len as usize) };
    let private_key = match EcdsaSecp256k1Sha256::parse_private_key(private_bytes) {
        Ok(key) => key,
        Err(_) => return ERR_SECP_PARSE,
    };
    let signature = match EcdsaSecp256k1Sha256::try_sign(message, &private_key) {
        Ok(signature) => signature,
        Err(_) => return ERR_SECP_SIGN,
    };
    if signature.len() != SECP256K1_SIGNATURE_LEN {
        return ERR_SECP_SIGN;
    }
    if out_signature_len < signature.len() as c_ulong {
        return ERR_BUFFER_TOO_SMALL;
    }
    unsafe {
        ptr::copy_nonoverlapping(
            signature.as_ptr(),
            out_signature_ptr,
            SECP256K1_SIGNATURE_LEN,
        );
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_secp256k1_verify(
    public_ptr: *const c_uchar,
    public_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    signature_ptr: *const c_uchar,
    signature_len: c_ulong,
) -> c_int {
    if public_ptr.is_null() || message_ptr.is_null() || signature_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if public_len != SECP256K1_PUBLIC_LEN as c_ulong
        || signature_len != SECP256K1_SIGNATURE_LEN as c_ulong
    {
        return ERR_SECP_PARSE;
    }

    let public_bytes = unsafe { slice::from_raw_parts(public_ptr, public_len as usize) };
    let message = unsafe { slice::from_raw_parts(message_ptr, message_len as usize) };
    let signature_bytes = unsafe { slice::from_raw_parts(signature_ptr, signature_len as usize) };
    let public_key = match EcdsaSecp256k1Sha256::parse_public_key(public_bytes) {
        Ok(pk) => pk,
        Err(_) => return ERR_SECP_PARSE,
    };
    match EcdsaSecp256k1Sha256::verify(message, signature_bytes, &public_key) {
        Ok(()) => 1,
        Err(CryptoError::BadSignature) => 0,
        Err(_) => ERR_SECP_VERIFY,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sm2_default_distid(
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    let distid = Sm2PublicKey::default_distid();
    match unsafe { write_bytes(out_ptr, out_len, distid.as_bytes()) } {
        Ok(()) => 0,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sm2_keypair_from_seed(
    distid_ptr: *const c_char,
    distid_len: c_ulong,
    seed_ptr: *const c_uchar,
    seed_len: c_ulong,
    out_private_ptr: *mut c_uchar,
    out_private_len: c_ulong,
    out_public_ptr: *mut c_uchar,
    out_public_len: c_ulong,
) -> c_int {
    if seed_ptr.is_null() || out_private_ptr.is_null() || out_public_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if out_private_len < 32 || out_public_len < 65 {
        return ERR_BUFFER_TOO_SMALL;
    }
    let distid = match unsafe { read_distid_or_default(distid_ptr, distid_len) } {
        Ok(d) => d,
        Err(err) => return err.code(),
    };
    let seed = unsafe { slice::from_raw_parts(seed_ptr, seed_len as usize) };
    let key = match Sm2PrivateKey::from_seed(distid, seed) {
        Ok(k) => k,
        Err(_) => return ERR_SM2_DERIVE,
    };
    let private_bytes = Zeroizing::new(key.secret_bytes());
    let private_bytes_slice: &[u8] = private_bytes.as_ref();
    let public_bytes = key.public_key().to_sec1_bytes(false);
    unsafe {
        ptr::copy_nonoverlapping(
            private_bytes_slice.as_ptr(),
            out_private_ptr,
            private_bytes_slice.len(),
        );
        ptr::copy_nonoverlapping(public_bytes.as_ptr(), out_public_ptr, public_bytes.len());
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sm2_sign(
    distid_ptr: *const c_char,
    distid_len: c_ulong,
    private_ptr: *const c_uchar,
    private_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    out_signature_ptr: *mut c_uchar,
    out_signature_len: c_ulong,
) -> c_int {
    if private_ptr.is_null() || message_ptr.is_null() || out_signature_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if private_len != 32 || out_signature_len < Sm2Signature::LENGTH as c_ulong {
        return ERR_SM2_PARSE;
    }
    let distid = match unsafe { read_distid_or_default(distid_ptr, distid_len) } {
        Ok(d) => d,
        Err(err) => return err.code(),
    };
    let private_bytes = unsafe { slice::from_raw_parts(private_ptr, private_len as usize) };
    let message = unsafe { slice::from_raw_parts(message_ptr, message_len as usize) };
    let key = match Sm2PrivateKey::from_bytes(distid, private_bytes) {
        Ok(k) => k,
        Err(_) => return ERR_SM2_PARSE,
    };
    let signature = match key.try_sign(message) {
        Ok(signature) => signature,
        Err(_) => return ERR_SM2_SIGN,
    };
    let sig_bytes = signature.to_bytes();
    unsafe {
        ptr::copy_nonoverlapping(sig_bytes.as_ptr(), out_signature_ptr, Sm2Signature::LENGTH);
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sm2_verify(
    distid_ptr: *const c_char,
    distid_len: c_ulong,
    public_ptr: *const c_uchar,
    public_len: c_ulong,
    message_ptr: *const c_uchar,
    message_len: c_ulong,
    signature_ptr: *const c_uchar,
    signature_len: c_ulong,
) -> c_int {
    if public_ptr.is_null() || message_ptr.is_null() || signature_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if public_len != 65 || signature_len != Sm2Signature::LENGTH as c_ulong {
        return ERR_SM2_PARSE;
    }
    let distid = match unsafe { read_distid_or_default(distid_ptr, distid_len) } {
        Ok(d) => d,
        Err(err) => return err.code(),
    };
    let public_bytes = unsafe { slice::from_raw_parts(public_ptr, public_len as usize) };
    let message = unsafe { slice::from_raw_parts(message_ptr, message_len as usize) };
    let signature_bytes = unsafe { slice::from_raw_parts(signature_ptr, signature_len as usize) };
    let public = match Sm2PublicKey::from_sec1_bytes(&distid, public_bytes) {
        Ok(pk) => pk,
        Err(_) => return ERR_SM2_PARSE,
    };
    let mut sig_raw = [0u8; Sm2Signature::LENGTH];
    sig_raw.copy_from_slice(signature_bytes);
    let signature = match Sm2Signature::from_bytes(&sig_raw) {
        Ok(sig) => sig,
        Err(_) => return ERR_SM2_PARSE,
    };
    match public.verify(message, &signature) {
        Ok(()) => 1,
        Err(CryptoError::BadSignature) => 0,
        Err(_) => ERR_SM2_VERIFY,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sm2_public_key_prefixed(
    distid_ptr: *const c_char,
    distid_len: c_ulong,
    public_ptr: *const c_uchar,
    public_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    if public_ptr.is_null() || out_ptr.is_null() || out_len.is_null() {
        return ERR_NULL_PTR;
    }
    if public_len != 65 {
        return ERR_SM2_PARSE;
    }
    let distid = match unsafe { read_distid_or_default(distid_ptr, distid_len) } {
        Ok(d) => d,
        Err(err) => return err.code(),
    };
    let public_bytes = unsafe { slice::from_raw_parts(public_ptr, public_len as usize) };
    let public = match Sm2PublicKey::from_sec1_bytes(&distid, public_bytes) {
        Ok(pk) => pk,
        Err(_) => return ERR_SM2_PARSE,
    };
    let prefixed = match public.try_to_prefixed_string() {
        Ok(value) => value,
        Err(_) => return ERR_SM2_PARSE,
    };
    match unsafe { write_bytes(out_ptr, out_len, prefixed.as_bytes()) } {
        Ok(()) => 0,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sm2_public_key_multihash(
    distid_ptr: *const c_char,
    distid_len: c_ulong,
    public_ptr: *const c_uchar,
    public_len: c_ulong,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    let status = unsafe {
        connect_norito_sm2_public_key_prefixed(
            distid_ptr, distid_len, public_ptr, public_len, out_ptr, out_len,
        )
    };
    if status != 0 {
        return status;
    }
    if out_ptr.is_null() || out_len.is_null() {
        return ERR_NULL_PTR;
    }
    unsafe {
        let ptr = *out_ptr;
        if ptr.is_null() {
            return ERR_ALLOC;
        }
        let len = *out_len as usize;
        let slice = slice::from_raw_parts_mut(ptr, len);
        let mut string = match std::str::from_utf8(slice) {
            Ok(s) => s.to_owned(),
            Err(_) => return ERR_UTF8,
        };
        if let Some(stripped) = string.strip_prefix("sm2:") {
            string = stripped.to_owned();
        }
        free(ptr as *mut _);
        match write_bytes(out_ptr, out_len, string.as_bytes()) {
            Ok(()) => 0,
            Err(code) => code,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sm2_compute_za(
    distid_ptr: *const c_char,
    distid_len: c_ulong,
    public_ptr: *const c_uchar,
    public_len: c_ulong,
    out_za_ptr: *mut c_uchar,
    out_za_len: c_ulong,
) -> c_int {
    if public_ptr.is_null() || out_za_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if public_len != 65 || out_za_len < 32 {
        return ERR_BUFFER_TOO_SMALL;
    }
    let distid = match unsafe { read_distid_or_default(distid_ptr, distid_len) } {
        Ok(d) => d,
        Err(err) => return err.code(),
    };
    let public_bytes = unsafe { slice::from_raw_parts(public_ptr, public_len as usize) };
    let public = match Sm2PublicKey::from_sec1_bytes(&distid, public_bytes) {
        Ok(pk) => pk,
        Err(_) => return ERR_SM2_PARSE,
    };
    let za = match public.compute_z(&distid) {
        Ok(za) => za,
        Err(_) => return ERR_SM2_PARSE,
    };
    unsafe {
        ptr::copy_nonoverlapping(za.as_ptr(), out_za_ptr, za.len());
    }
    0
}

#[cfg(test)]
#[path = "cfg_tests/support.rs"]
mod test_support;

#[cfg(test)]
#[path = "cfg_tests/accel_tests.rs"]
mod accel_tests;

#[cfg(test)]
#[path = "cfg_tests/secp256k1_tests.rs"]
mod secp256k1_tests;

ed25519_forward_export! {
    fn connect_norito_encode_mint_signed_transaction(
        nonce: u32,
        nonce_present: c_uchar,
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        quantity_ptr: *const c_char,
        quantity_len: c_ulong,
        destination_ptr: *const c_char,
        destination_len: c_ulong,
    ) => connect_norito_encode_mint_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_mint_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        nonce: u32,
        nonce_present: c_uchar,
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        quantity_ptr: *const c_char,
        quantity_len: c_ulong,
        destination_ptr: *const c_char,
        destination_len: c_ulong,
    ) => {
    unsafe {
        encode_asset_operation_signed_transaction(
            AssetTransactionOperation::Mint,
            AssetInputPointers {
                chain: (chain_ptr, chain_len),
                authority: (authority_ptr, authority_len),
                asset_definition: (asset_definition_ptr, asset_definition_len),
                quantity: (quantity_ptr, quantity_len),
                destination: (destination_ptr, destination_len),
                creation_time_ms,
                ttl: (ttl_ms, ttl_present),
                nonce: (nonce, nonce_present),
                fee_payment: (fee_payment_json_ptr, fee_payment_json_len),
                private_key: (private_key_ptr, private_key_len),
                algorithm_code,
                signed_output: (out_signed_ptr, out_signed_len),
                hash_output: (out_hash_ptr, out_hash_len),
            },
        )
    }
}
}

ed25519_forward_export! {
    fn connect_norito_encode_multisig_register_signed_transaction(
        spec_ptr: *const c_char,
        spec_len: c_ulong,
        account_ptr: *const c_char,
        account_len: c_ulong,
    ) => connect_norito_encode_multisig_register_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_multisig_register_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        spec_ptr: *const c_char,
        spec_len: c_ulong,
        account_ptr: *const c_char,
        account_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        if account_ptr.is_null() {
            return Err(NullPointerError);
        }
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let account_str = unsafe { read_string_bridge(account_ptr, account_len) }?;
        let account = parse_account_id(account_str)?;
        let spec = parse_multisig_spec_bytes(spec_ptr, spec_len)?;
        let register = MultisigRegister::with_account(account, None::<DomainId>, spec);
        transaction.encode_instruction(InstructionBox::from(register))
    })())

}
}

ed25519_forward_export! {
    fn connect_norito_encode_burn_signed_transaction(
        nonce: u32,
        nonce_present: c_uchar,
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        quantity_ptr: *const c_char,
        quantity_len: c_ulong,
        destination_ptr: *const c_char,
        destination_len: c_ulong,
    ) => connect_norito_encode_burn_signed_transaction_alg;
}

ed25519_forward_export! {
    fn connect_norito_encode_claim_identifier_signed_transaction(
        account_ptr: *const c_char,
        account_len: c_ulong,
        receipt_ptr: *const c_char,
        receipt_len: c_ulong,
    ) => connect_norito_encode_claim_identifier_signed_transaction_alg;
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_claim_identifier_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        account_ptr: *const c_char,
        account_len: c_ulong,
        receipt_ptr: *const c_char,
        receipt_len: c_ulong,
    ) => {
    bridge_result_to_code((|| {
        if account_ptr.is_null() {
            return Err(NullPointerError);
        }
        let transaction = unsafe {
            SignedInstructionBridge::read(
                (chain_ptr, chain_len),
                (authority_ptr, authority_len),
                creation_time_ms,
                (ttl_ms, ttl_present),
                (fee_payment_json_ptr, fee_payment_json_len),
                (private_key_ptr, private_key_len),
                algorithm_code,
                (out_signed_ptr, out_signed_len),
                (out_hash_ptr, out_hash_len),
            )?
        };
        let account_str = unsafe { read_string_bridge(account_ptr, account_len) }?;
        let account = parse_account_id(account_str)?;
        let receipt = parse_identifier_receipt_bytes(receipt_ptr, receipt_len)?;
        validate_identifier_claim_account(&account, &receipt)?;
        transaction.encode_instruction(InstructionBox::from(ClaimIdentifier { account, receipt }))
    })())

}
}

signed_algorithm_export! {
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn connect_norito_encode_burn_signed_transaction_alg(
        common [
            chain_ptr chain_len authority_ptr authority_len creation_time_ms ttl_ms ttl_present
            fee_payment_json_ptr fee_payment_json_len private_key_ptr private_key_len algorithm_code out_signed_ptr out_signed_len out_hash_ptr out_hash_len
        ]
        nonce: u32,
        nonce_present: c_uchar,
        asset_definition_ptr: *const c_char,
        asset_definition_len: c_ulong,
        quantity_ptr: *const c_char,
        quantity_len: c_ulong,
        destination_ptr: *const c_char,
        destination_len: c_ulong,
    ) => {
    unsafe {
        encode_asset_operation_signed_transaction(
            AssetTransactionOperation::Burn,
            AssetInputPointers {
                chain: (chain_ptr, chain_len),
                authority: (authority_ptr, authority_len),
                asset_definition: (asset_definition_ptr, asset_definition_len),
                quantity: (quantity_ptr, quantity_len),
                destination: (destination_ptr, destination_len),
                creation_time_ms,
                ttl: (ttl_ms, ttl_present),
                nonce: (nonce, nonce_present),
                fee_payment: (fee_payment_json_ptr, fee_payment_json_len),
                private_key: (private_key_ptr, private_key_len),
                algorithm_code,
                signed_output: (out_signed_ptr, out_signed_len),
                hash_output: (out_hash_ptr, out_hash_len),
            },
        )
    }
}
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_signed_transaction_json(
    signed_ptr: *const c_uchar,
    signed_len: c_ulong,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if signed_ptr.is_null() || out_json_ptr.is_null() || out_json_len.is_null() {
            return -1;
        }
        let bytes = slice::from_raw_parts(signed_ptr, signed_len as usize);
        let tx = match decode_signed_transaction(bytes) {
            Ok(v) => v,
            Err(_) => return -2,
        };
        let mut json_value = match norito::json::value::to_value(&tx) {
            Ok(value) => value,
            Err(_) => return -3,
        };
        if let JsonValue::Object(root) = &mut json_value {
            root.insert(
                "bridge_debug".into(),
                signed_transaction_bridge_debug_json(&tx),
            );
        }
        let json_bytes = match norito::json::to_vec(&json_value) {
            Ok(vec) => vec,
            Err(_) => return -3,
        };
        if let Err(code) = write_bytes(out_json_ptr, out_json_len, &json_bytes) {
            return code;
        }
        0
    }
}

#[doc = "Decode a canonical internal `AssetId` balance-bucket literal into readable JSON fields.\n\nResponse JSON object fields:\n- `asset_id`: canonical internal asset balance-bucket literal\n  (`<base58-asset-definition-id>#<i105-account-id>`)\n- `asset_definition_id`: canonical asset definition id (unprefixed Base58 address)\n- `account_id`: canonical I105 account id (i105 literal)\n\n# Safety\nAll pointer arguments must be valid and non-null."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_asset_id_json(
    asset_ptr: *const c_char,
    asset_len: c_ulong,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    bridge_result_to_code((|| -> BridgeResult<()> {
        if out_json_ptr.is_null() || out_json_len.is_null() {
            return Err(NullPointerError);
        }
        let asset_literal = unsafe { read_string_bridge(asset_ptr, asset_len) }?;
        let asset = AssetId::parse_literal(&asset_literal).map_err(|_| BridgeError::AssetId)?;
        let payload = JsonValue::Object(JsonMap::from_iter([
            (
                "asset_id".to_owned(),
                JsonValue::String(asset.canonical_literal()),
            ),
            (
                "asset_definition_id".to_owned(),
                JsonValue::String(asset.definition().to_string()),
            ),
            (
                "account_id".to_owned(),
                JsonValue::String(asset.account().to_string()),
            ),
        ]));
        let json_bytes = norito::json::to_vec(&payload).map_err(|_| BridgeError::JsonSerialize)?;
        unsafe { write_bytes_bridge(out_json_ptr, out_json_len, &json_bytes) }
    })())
}

#[doc = "Decode a Norito-encoded `TransactionSubmissionReceipt` into JSON.\n\n# Safety\nAll pointer arguments must be valid and non-null."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_decode_transaction_receipt_json(
    receipt_ptr: *const c_uchar,
    receipt_len: c_ulong,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    unsafe {
        if receipt_ptr.is_null() || out_json_ptr.is_null() || out_json_len.is_null() {
            return -1;
        }
        let bytes = slice::from_raw_parts(receipt_ptr, receipt_len as usize);
        let receipt: TransactionSubmissionReceipt = match norito::decode_from_bytes(bytes) {
            Ok(v) => v,
            Err(_) => return -2,
        };
        let json_bytes = match norito::json::to_vec(&receipt) {
            Ok(vec) => vec,
            Err(_) => return -3,
        };
        if let Err(code) = write_bytes(out_json_ptr, out_json_len, &json_bytes) {
            return code;
        }
        0
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct connect_norito_acceleration_config {
    pub enable_simd: u8,
    pub enable_metal: u8,
    pub enable_cuda: u8,
    pub max_gpus: u64,
    pub max_gpus_present: u8,
    pub merkle_min_leaves_gpu: u64,
    pub merkle_min_leaves_gpu_present: u8,
    pub merkle_min_leaves_metal: u64,
    pub merkle_min_leaves_metal_present: u8,
    pub merkle_min_leaves_cuda: u64,
    pub merkle_min_leaves_cuda_present: u8,
    pub prefer_cpu_sha2_max_leaves_aarch64: u64,
    pub prefer_cpu_sha2_max_leaves_aarch64_present: u8,
    pub prefer_cpu_sha2_max_leaves_x86: u64,
    pub prefer_cpu_sha2_max_leaves_x86_present: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct connect_norito_acceleration_backend_status {
    pub supported: u8,
    pub configured: u8,
    pub available: u8,
    pub parity_ok: u8,
    pub last_error_ptr: *mut c_uchar,
    pub last_error_len: c_ulong,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct connect_norito_acceleration_state {
    pub config: connect_norito_acceleration_config,
    pub simd: connect_norito_acceleration_backend_status,
    pub metal: connect_norito_acceleration_backend_status,
    pub cuda: connect_norito_acceleration_backend_status,
}

fn encode_acceleration_config(cfg: AccelerationConfig) -> connect_norito_acceleration_config {
    let (max_gpus, max_gpus_present) = option_to_ffi(cfg.max_gpus);
    let (merkle_min_leaves_gpu, merkle_min_leaves_gpu_present) =
        option_to_ffi(cfg.merkle_min_leaves_gpu);
    let (merkle_min_leaves_metal, merkle_min_leaves_metal_present) =
        option_to_ffi(cfg.merkle_min_leaves_metal);
    let (merkle_min_leaves_cuda, merkle_min_leaves_cuda_present) =
        option_to_ffi(cfg.merkle_min_leaves_cuda);
    let (prefer_cpu_sha2_max_leaves_aarch64, prefer_cpu_sha2_max_leaves_aarch64_present) =
        option_to_ffi(cfg.prefer_cpu_sha2_max_leaves_aarch64);
    let (prefer_cpu_sha2_max_leaves_x86, prefer_cpu_sha2_max_leaves_x86_present) =
        option_to_ffi(cfg.prefer_cpu_sha2_max_leaves_x86);

    connect_norito_acceleration_config {
        enable_simd: bool_to_u8(cfg.enable_simd),
        enable_metal: bool_to_u8(cfg.enable_metal),
        enable_cuda: bool_to_u8(cfg.enable_cuda),
        max_gpus,
        max_gpus_present,
        merkle_min_leaves_gpu,
        merkle_min_leaves_gpu_present,
        merkle_min_leaves_metal,
        merkle_min_leaves_metal_present,
        merkle_min_leaves_cuda,
        merkle_min_leaves_cuda_present,
        prefer_cpu_sha2_max_leaves_aarch64,
        prefer_cpu_sha2_max_leaves_aarch64_present,
        prefer_cpu_sha2_max_leaves_x86,
        prefer_cpu_sha2_max_leaves_x86_present,
    }
}

fn encode_backend_status(
    status: BackendRuntimeStatus,
    last_error: Option<String>,
) -> connect_norito_acceleration_backend_status {
    let (last_error_ptr, last_error_len) = if let Some(message) = last_error {
        let bytes = message.into_bytes();
        if bytes.is_empty() {
            (ptr::null_mut(), 0)
        } else {
            let len = bytes.len();
            let mem = unsafe { malloc(len) };
            if mem.is_null() {
                (ptr::null_mut(), 0)
            } else {
                unsafe {
                    ptr::copy_nonoverlapping(bytes.as_ptr(), mem as *mut u8, len);
                }
                (mem as *mut u8, len as c_ulong)
            }
        }
    } else {
        (ptr::null_mut(), 0)
    };

    connect_norito_acceleration_backend_status {
        supported: bool_to_u8(status.supported),
        configured: bool_to_u8(status.configured),
        available: bool_to_u8(status.available),
        parity_ok: bool_to_u8(status.parity_ok),
        last_error_ptr,
        last_error_len,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_set_acceleration_config(
    cfg: *const connect_norito_acceleration_config,
) {
    unsafe {
        let cfg = if let Some(cfg_ref) = cfg.as_ref() {
            cfg_ref
        } else {
            ivm::set_acceleration_config(AccelerationConfig::default());
            return;
        };

        let bool_from = |v: u8| v != 0;
        let usize_option = |present: u8, value: u64| {
            if present != 0 {
                Some(value as usize)
            } else {
                None
            }
        };

        let rust_cfg = AccelerationConfig {
            enable_simd: bool_from(cfg.enable_simd),
            enable_metal: bool_from(cfg.enable_metal),
            enable_cuda: bool_from(cfg.enable_cuda),
            max_gpus: usize_option(cfg.max_gpus_present, cfg.max_gpus),
            merkle_min_leaves_gpu: usize_option(
                cfg.merkle_min_leaves_gpu_present,
                cfg.merkle_min_leaves_gpu,
            ),
            merkle_min_leaves_metal: usize_option(
                cfg.merkle_min_leaves_metal_present,
                cfg.merkle_min_leaves_metal,
            ),
            merkle_min_leaves_cuda: usize_option(
                cfg.merkle_min_leaves_cuda_present,
                cfg.merkle_min_leaves_cuda,
            ),
            prefer_cpu_sha2_max_leaves_aarch64: usize_option(
                cfg.prefer_cpu_sha2_max_leaves_aarch64_present,
                cfg.prefer_cpu_sha2_max_leaves_aarch64,
            ),
            prefer_cpu_sha2_max_leaves_x86: usize_option(
                cfg.prefer_cpu_sha2_max_leaves_x86_present,
                cfg.prefer_cpu_sha2_max_leaves_x86,
            ),
        };

        ivm::set_acceleration_config(rust_cfg);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_get_acceleration_config(
    out_cfg: *mut connect_norito_acceleration_config,
) -> c_int {
    unsafe {
        if out_cfg.is_null() {
            return -1;
        }
        let cfg = ivm::acceleration_config();
        let encoded = encode_acceleration_config(cfg);
        ptr::write(out_cfg, encoded);
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_get_acceleration_state(
    out_state: *mut connect_norito_acceleration_state,
) -> c_int {
    unsafe {
        if out_state.is_null() {
            return -1;
        }
        let cfg = ivm::acceleration_config();
        let runtime = ivm::acceleration_runtime_status();
        let errors = ivm::acceleration_runtime_errors();
        let ivm::AccelerationErrorStatus { simd, metal, cuda } = errors;
        let state = connect_norito_acceleration_state {
            config: encode_acceleration_config(cfg),
            simd: encode_backend_status(runtime.simd, simd),
            metal: encode_backend_status(runtime.metal, metal),
            cuda: encode_backend_status(runtime.cuda, cuda),
        };
        ptr::write(out_state, state);
        0
    }
}

// JNI symbol names are part of the Java/Kotlin ABI, so callers provide every
// complete identifier explicitly instead of deriving names in the macro. The
// dual form's `fn Name()` entries declare export names; the signature following
// the list is shared by both generated functions.
macro_rules! jni_platform_export {
    (
        raw
        $(#[$attribute:meta])*
        pub unsafe extern "system" fn $name:ident(
            $($argument:tt)*
        ) $(-> $return_type:ty)? => $body:block
    ) => {
        $(#[$attribute])*
        pub unsafe extern "system" fn $name($($argument)*) $(-> $return_type)? $body
    };
    (
        $(#[$attribute:meta])*
        $name:ident args [$($argument:tt)*] $(-> $return_type:ty)? => $body:block
    ) => {
        #[cfg(any(
            target_os = "android",
            target_os = "linux",
            target_os = "macos",
            target_os = "windows"
        ))]
        $(#[$attribute])*
        #[allow(clippy::missing_safety_doc)]
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name($($argument)*) $(-> $return_type)? $body
    };
}

macro_rules! jni_platform_forward_alias {
    (
        @collect
        [$($attribute:tt)*]
        [$first_name:ident, $second_name:ident]
        [$($return_type:tt)*]
        [$($first_signature:tt)*]
        [$($second_signature:tt)*]
        [$($argument_name:ident,)*]
        []
        => $body:block
    ) => {
        jni_platform_export! {
            $($attribute)*
            $first_name args [$($first_signature)*] $($return_type)* => $body
        }
        jni_platform_export! {
            $($attribute)*
            $second_name args [$($second_signature)*] $($return_type)* => {
                unsafe { $first_name($($argument_name),*) }
            }
        }
    };
    (
        @collect
        $attributes:tt
        $names:tt
        $return_type:tt
        [$($first_signature:tt)*]
        [$($second_signature:tt)*]
        [$($argument_name:ident,)*]
        [mut $argument:ident: $argument_type:ty, $($remaining:tt)*]
        => $body:block
    ) => {
        jni_platform_forward_alias! {
            @collect
            $attributes
            $names
            $return_type
            [$($first_signature)* mut $argument: $argument_type,]
            [$($second_signature)* $argument: $argument_type,]
            [$($argument_name,)* $argument,]
            [$($remaining)*]
            => $body
        }
    };
    (
        @collect
        $attributes:tt
        $names:tt
        $return_type:tt
        [$($first_signature:tt)*]
        [$($second_signature:tt)*]
        [$($argument_name:ident,)*]
        [$argument:ident: $argument_type:ty, $($remaining:tt)*]
        => $body:block
    ) => {
        jni_platform_forward_alias! {
            @collect
            $attributes
            $names
            $return_type
            [$($first_signature)* $argument: $argument_type,]
            [$($second_signature)* $argument: $argument_type,]
            [$($argument_name,)* $argument,]
            [$($remaining)*]
            => $body
        }
    };
}

macro_rules! jni_platform_dual_export {
    (
        $(#[$attribute:meta])*
        [fn $first_name:ident(), fn $second_name:ident() $(,)?]
        args [$($argument:tt)*] $(-> $return_type:ty)? => $body:block
    ) => {
        jni_platform_forward_alias! {
            @collect
            [$(#[$attribute])*]
            [$first_name, $second_name]
            [$(-> $return_type)?]
            []
            []
            []
            [$($argument)*]
            => $body
        }
    };
}

// Apply the platform predicate once to the JNI-only support layer. Keeping the
// items in the library preserves their private sharing while avoiding hundreds
// of repeated target predicates in the source presented to rustc.
macro_rules! jni_platform_items {
    ($($item:item)*) => {
        $(
            #[cfg(any(
                target_os = "android",
                target_os = "linux",
                target_os = "macos",
                target_os = "windows"
            ))]
            $item
        )*
    };
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativeCudaAvailable args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jboolean => {
    use std::panic::catch_unwind;

    use jni::sys::{JNI_FALSE, JNI_TRUE};

    let available = catch_unwind(ivm::cuda_available).unwrap_or(false);
    if available { JNI_TRUE } else { JNI_FALSE }
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativeCudaDisabled args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jboolean => {
    use std::panic::catch_unwind;

    use jni::sys::{JNI_FALSE, JNI_TRUE};

    let disabled = catch_unwind(ivm::cuda_disabled).unwrap_or(false);
    if disabled { JNI_TRUE } else { JNI_FALSE }
}
}

jni_platform_items! {
use jni::{
    JNIEnv,
    objects::{JByteArray, JClass, JLongArray, JObject, JObjectArray},
    sys::{JNI_FALSE, JNI_TRUE, jboolean, jbyteArray, jint, jlong, jobjectArray},
};

fn throw_java_illegal_argument(env: &mut JNIEnv<'_>, message: String) {
    let _ = env.throw_new("java/lang/IllegalArgumentException", message);
}

fn throw_java_illegal_state(env: &mut JNIEnv<'_>, message: String) {
    let _ = env.throw_new("java/lang/IllegalStateException", message);
}

fn java_result_or_throw<T>(
    env: &mut JNIEnv<'_>,
    result: Result<T, String>,
    throw: fn(&mut JNIEnv<'_>, String),
    fallback: T,
) -> T {
    match result {
        Ok(value) => value,
        Err(message) => {
            throw(env, message);
            fallback
        }
    }
}

fn catch_unwind_to_java<T, F>(env: &mut JNIEnv<'_>, label: &str, f: F) -> Option<T>
where
    F: FnOnce() -> T,
{
    use std::panic::{AssertUnwindSafe, catch_unwind};

    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => Some(value),
        Err(_) => {
            throw_java_illegal_state(env, format!("{label} panicked"));
            None
        }
    }
}

fn read_java_byte_array(
    env: &mut JNIEnv<'_>,
    array: &JByteArray<'_>,
    context: &str,
) -> Option<Vec<u8>> {
    let _len = match env.get_array_length(array) {
        Ok(value) => value,
        Err(err) => {
            throw_java_illegal_argument(
                env,
                format!("{context} failed to read array length: {err}"),
            );
            return None;
        }
    } as usize;
    env.convert_byte_array(array).map_or_else(
        |err| {
            throw_java_illegal_state(
                env,
                format!("{context} failed to read array contents: {err}"),
            );
            None
        },
        Some,
    )
}

fn read_java_byte_array_bounded(
    env: &mut JNIEnv<'_>,
    array: &JByteArray<'_>,
    context: &str,
    maximum: usize,
) -> Option<Vec<u8>> {
    let len = match env.get_array_length(array) {
        Ok(value) => usize::try_from(value).ok(),
        Err(err) => {
            throw_java_illegal_argument(
                env,
                format!("{context} failed to read array length: {err}"),
            );
            return None;
        }
    }?;
    if kagemusha_archive_out_of_bounds_for(len, maximum) {
        throw_java_illegal_argument(env, format!("{context} must contain 1..{maximum} bytes"));
        return None;
    }
    env.convert_byte_array(array).map_or_else(
        |err| {
            throw_java_illegal_state(
                env,
                format!("{context} failed to read array contents: {err}"),
            );
            None
        },
        Some,
    )
}

fn java_positive_u64(value: jlong, error: &str) -> Result<u64, String> {
    u64::try_from(value)
        .ok()
        .filter(|value| *value != 0)
        .ok_or_else(|| error.to_owned())
}

fn java_native_status(status: c_int, operation: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!(
            "{operation} rejected with native status {status}"
        ))
    }
}

fn java_bounded_fixed32(
    env: &mut JNIEnv<'_>,
    array: &JByteArray<'_>,
    context: &str,
    length_error: &str,
    zero_error: Option<&str>,
) -> Result<[u8; 32], String> {
    let value: [u8; 32] = read_java_byte_array_bounded(env, array, context, 32)
        .ok_or_else(|| length_error.to_owned())?
        .try_into()
        .map_err(|_| length_error.to_owned())?;
    if value == [0; 32]
        && let Some(error) = zero_error
    {
        return Err(error.to_owned());
    }
    Ok(value)
}

fn java_byte_array_raw(
    env: &mut JNIEnv<'_>,
    bytes: &[u8],
) -> Result<jbyteArray, String> {
    env.byte_array_from_slice(bytes)
        .map(JByteArray::into_raw)
        .map_err(|error| error.to_string())
}

fn java_validation_fee_policy_proof_result(
    env: &mut JNIEnv<'_>,
    body: impl FnOnce(&mut JNIEnv<'_>) -> Result<Vec<u8>, String>,
) -> jbyteArray {
    match body(env).and_then(|bytes| {
        java_byte_array_raw(env, &bytes)
    }) {
        Ok(array) => array,
        Err(message) => {
            throw_java_illegal_argument(env, format!("validation-fee consensus proof: {message}"));
            std::ptr::null_mut()
        }
    }
}

jni_platform_export! {
    /// Report the exact native ABI required by the validation-fee proof bridge.
    Java_org_hyperledger_iroha_sdk_validationfee_ValidationFeeConsensusProofBridge_nativeBridgeAbiVersion args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jint => {
    CONNECT_NORITO_BRIDGE_ABI_VERSION as jint
}
}

jni_platform_export! {
    /// JNI projection of
    /// [`connect_norito_validation_fee_current_policy_proof_request_v1`].
    Java_org_hyperledger_iroha_sdk_validationfee_ValidationFeeConsensusProofBridge_nativeEncodeCurrentPolicyProofRequestV1 args [mut env: JNIEnv<'_>, _class: JClass<'_>, trusted_checkpoint_height: jlong, trusted_checkpoint_context_id: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_validation_fee_policy_proof_result(env, |env| {
        let trusted_checkpoint_height = java_positive_u64(
            trusted_checkpoint_height,
            "trustedCheckpointHeight must be positive",
        )?;
        let trusted_checkpoint_context_id = java_bounded_fixed32(
            env,
            &trusted_checkpoint_context_id,
            "trustedCheckpointContextId",
            "trustedCheckpointContextId must contain exactly 32 bytes",
            None,
        )?;
        validation_fee_current_policy_proof_request_v1(
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )
        .map_err(|_| "trusted checkpoint was rejected".to_owned())
    })
}
}

jni_platform_export! {
    /// JNI projection of
    /// [`connect_norito_validation_fee_current_policy_proof_verify_v1`].
    #[allow(clippy::too_many_arguments)]
    Java_org_hyperledger_iroha_sdk_validationfee_ValidationFeeConsensusProofBridge_nativeVerifyCurrentPolicyProofV1 args [mut env: JNIEnv<'_>, _class: JClass<'_>, proof_norito: JByteArray<'_>, chain_id: JByteArray<'_>, bound_genesis_hash: JByteArray<'_>, policy_chain_genesis_hash: JByteArray<'_>, trusted_checkpoint_height: jlong, trusted_checkpoint_context_id: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_validation_fee_policy_proof_result(env, |env| {
        let proof = read_java_byte_array_bounded(
            env,
            &proof_norito,
            "proofNorito",
            VALIDATION_FEE_POLICY_PROOF_MAX_RESPONSE_BYTES,
        )
        .ok_or_else(|| "proofNorito must be a bounded nonempty archive".to_owned())?;
        let chain_id = read_java_byte_array_bounded(env, &chain_id, "chainId", 256)
            .ok_or_else(|| "chainId must be bounded nonempty UTF-8".to_owned())
            .and_then(|bytes| {
                String::from_utf8(bytes).map_err(|_| "chainId must be UTF-8".to_owned())
            })?
            .parse::<ChainId>()
            .map_err(|_| "chainId is invalid".to_owned())?;
        let bound_genesis_hash = java_bounded_fixed32(
            env,
            &bound_genesis_hash,
            "boundGenesisHash",
            "boundGenesisHash must contain exactly 32 bytes",
            None,
        )?;
        let policy_chain_genesis_hash = java_bounded_fixed32(
            env,
            &policy_chain_genesis_hash,
            "policyChainGenesisHash",
            "policyChainGenesisHash must contain exactly 32 bytes",
            None,
        )?;
        let trusted_checkpoint_height = java_positive_u64(
            trusted_checkpoint_height,
            "trustedCheckpointHeight must be positive",
        )?;
        let trusted_checkpoint_context_id = java_bounded_fixed32(
            env,
            &trusted_checkpoint_context_id,
            "trustedCheckpointContextId",
            "trustedCheckpointContextId must contain exactly 32 bytes",
            None,
        )?;
        validation_fee_current_policy_proof_verify_v1(
            &proof,
            chain_id,
            bound_genesis_hash,
            policy_chain_genesis_hash,
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )
        .map_err(|_| {
            "proof, finality, registry, or immutable deployment binding was rejected".to_owned()
        })
    })
}
}

fn java_sorafs_reference_generated_at(generated_at: jlong) -> Result<u64, String> {
    u64::try_from(generated_at).map_err(|_| "generatedAtUnix must be non-negative".to_owned())
}

fn read_java_sorafs_reference_byte_array(
    env: &mut JNIEnv<'_>,
    array: &JByteArray<'_>,
    field: &str,
    maximum: usize,
) -> Result<Vec<u8>, String> {
    let length = env
        .get_array_length(array)
        .map_err(|error| format!("failed to read {field} length: {error}"))?;
    let length = usize::try_from(length).map_err(|_| format!("{field} length is invalid"))?;
    if length > maximum {
        return Err(format!("{field} must be at most {maximum} bytes"));
    }
    read_java_byte_array(env, array, field)
        .ok_or_else(|| format!("failed to read {field} contents"))
}

fn read_java_sorafs_reference_byte_array_vector(
    env: &mut JNIEnv<'_>,
    values: &JObjectArray<'_>,
    field: &str,
    expected_count: Option<usize>,
    maximum_count: usize,
    maximum_bytes: usize,
) -> Result<Vec<Vec<u8>>, String> {
    let count = env
        .get_array_length(values)
        .map_err(|error| format!("failed to read {field} count: {error}"))?;
    let count = usize::try_from(count).map_err(|_| format!("{field} count is invalid"))?;
    if count == 0 || count > maximum_count {
        return Err(format!("{field} must contain 1..{maximum_count} entries"));
    }
    if let Some(expected_count) = expected_count
        && count != expected_count
    {
        return Err(format!(
            "{field} must contain exactly {expected_count} entries"
        ));
    }
    let mut result = Vec::with_capacity(count);
    for index in 0..count {
        let object = env
            .get_object_array_element(
                values,
                i32::try_from(index).map_err(|_| format!("{field} count is invalid"))?,
            )
            .map_err(|error| format!("failed to read {field}[{index}]: {error}"))?;
        if object.is_null() {
            return Err(format!("{field}[{index}] must be a byte array"));
        }
        let array = JByteArray::from(object);
        result.push(read_java_sorafs_reference_byte_array(
            env,
            &array,
            &format!("{field}[{index}]"),
            maximum_bytes,
        )?);
    }
    Ok(result)
}

unsafe fn java_sorafs_reference_buffer_bytes(
    buffer: sorafs_ffi::SorafsReferenceFfiBuffer,
) -> Vec<u8> {
    let bytes = if buffer.ptr.is_null() || buffer.len == 0 {
        Vec::new()
    } else {
        unsafe { slice::from_raw_parts(buffer.ptr.cast_const(), buffer.len) }.to_vec()
    };
    unsafe { sorafs_ffi::sorafs_reference_free_buffer(buffer) };
    bytes
}

unsafe fn java_sorafs_buffer_to_array(
    env: &mut JNIEnv<'_>,
    buffer: sorafs_ffi::SorafsReferenceFfiBuffer,
    context: &str,
) -> Result<jbyteArray, String> {
    let bytes = unsafe { java_sorafs_reference_buffer_bytes(buffer) };
    if bytes.is_empty() {
        return Err(format!("{context} returned empty outcome JSON"));
    }
    java_byte_array_raw(env, &bytes)
}

type JavaSorafsPayloadValidator = unsafe extern "C" fn(
    u32,
    *const u8,
    usize,
    *const u8,
    usize,
    u64,
) -> sorafs_ffi::SorafsReferenceFfiBuffer;

fn java_sorafs_reference_validate_payload_json(
    env: &mut JNIEnv<'_>,
    kind: jint,
    payload: JByteArray<'_>,
    label: JByteArray<'_>,
    generated_at: jlong,
    family: &str,
    validator: JavaSorafsPayloadValidator,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let payload_bytes = read_java_byte_array(env, &payload, "noritoBytes")
            .ok_or_else(|| format!("invalid {family} payload bytes"))?;
        let label_bytes = read_java_byte_array(env, &label, "label")
            .ok_or_else(|| format!("invalid {family} label bytes"))?;
        let kind = u32::try_from(kind).map_err(|_| "kind must be non-negative".to_owned())?;
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            validator(
                kind,
                payload_bytes.as_ptr(),
                payload_bytes.len(),
                label_bytes.as_ptr(),
                label_bytes.len(),
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(
                env,
                buffer,
                &format!("SoraFS {family} validation"),
            )
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_validate_appeal_finance_cancel_asset_lock_json(
    env: &mut JNIEnv<'_>,
    payload: JByteArray<'_>,
    label: JByteArray<'_>,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let payload_bytes = read_java_byte_array(env, &payload, "noritoBytes")
            .ok_or_else(|| "invalid appeal-finance CancelAssetLock payload bytes".to_owned())?;
        let label_bytes = read_java_byte_array(env, &label, "label")
            .ok_or_else(|| "invalid appeal-finance CancelAssetLock label bytes".to_owned())?;
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_ffi::sorafs_reference_validate_appeal_finance_cancel_asset_lock_json(
                payload_bytes.as_ptr(),
                payload_bytes.len(),
                label_bytes.as_ptr(),
                label_bytes.len(),
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(
                env,
                buffer,
                "SoraFS appeal-finance CancelAssetLock validation",
            )
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_validate_governance_log_node_json(
    env: &mut JNIEnv<'_>,
    payload: JByteArray<'_>,
    label: JByteArray<'_>,
    expected_node_cid: JByteArray<'_>,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let maximum_input = CONNECT_NORITO_SORAFS_REFERENCE_MAX_INPUT_BYTES_V1 as usize;
        let maximum_label = CONNECT_NORITO_SORAFS_REFERENCE_MAX_LABEL_BYTES_V1 as usize;
        let cid_bytes = CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_CID_BYTES_V1 as usize;
        let payload_bytes =
            read_java_sorafs_reference_byte_array(env, &payload, "noritoBytes", maximum_input)?;
        let label_bytes =
            read_java_sorafs_reference_byte_array(env, &label, "label", maximum_label)?;
        let expected_node_cid_bytes = read_java_sorafs_reference_byte_array(
            env,
            &expected_node_cid,
            "expectedNodeCid",
            cid_bytes,
        )?;
        if expected_node_cid_bytes.len() != cid_bytes {
            return Err(format!(
                "expectedNodeCid must contain exactly {cid_bytes} bytes"
            ));
        }
        let aggregate_bytes = payload_bytes
            .len()
            .checked_add(label_bytes.len())
            .and_then(|total| total.checked_add(expected_node_cid_bytes.len()))
            .ok_or_else(|| "governance log-node aggregate input length overflowed".to_owned())?;
        if aggregate_bytes > maximum_input {
            return Err(format!(
                "governance log-node inputs must total at most {maximum_input} bytes"
            ));
        }
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_ffi::sorafs_reference_validate_governance_json(
                payload_bytes.as_ptr(),
                payload_bytes.len(),
                label_bytes.as_ptr(),
                label_bytes.len(),
                expected_node_cid_bytes.as_ptr(),
                expected_node_cid_bytes.len(),
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(
                env,
                buffer,
                "SoraFS governance log-node validation",
            )
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_validate_governance_dag_block_json(
    env: &mut JNIEnv<'_>,
    payload: JByteArray<'_>,
    label: JByteArray<'_>,
    expected_block_cid: JByteArray<'_>,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let maximum_input = CONNECT_NORITO_SORAFS_REFERENCE_MAX_INPUT_BYTES_V1 as usize;
        let maximum_label = CONNECT_NORITO_SORAFS_REFERENCE_MAX_LABEL_BYTES_V1 as usize;
        let cid_bytes = CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_CID_BYTES_V1 as usize;
        let payload_bytes =
            read_java_sorafs_reference_byte_array(env, &payload, "noritoBytes", maximum_input)?;
        let label_bytes =
            read_java_sorafs_reference_byte_array(env, &label, "label", maximum_label)?;
        let expected_block_cid_bytes = read_java_sorafs_reference_byte_array(
            env,
            &expected_block_cid,
            "expectedBlockCid",
            cid_bytes,
        )?;
        if !expected_block_cid_bytes.is_empty() && expected_block_cid_bytes.len() != cid_bytes {
            return Err(format!(
                "expectedBlockCid must be empty or exactly {cid_bytes} bytes"
            ));
        }
        let aggregate_bytes = payload_bytes
            .len()
            .checked_add(label_bytes.len())
            .and_then(|total| total.checked_add(expected_block_cid_bytes.len()))
            .ok_or_else(|| "governance DAG block aggregate input length overflowed".to_owned())?;
        if aggregate_bytes > maximum_input {
            return Err(format!(
                "governance DAG block inputs must total at most {maximum_input} bytes"
            ));
        }
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_ffi::sorafs_reference_validate_governance_dag_block_json(
                payload_bytes.as_ptr(),
                payload_bytes.len(),
                label_bytes.as_ptr(),
                label_bytes.len(),
                expected_block_cid_bytes.as_ptr(),
                expected_block_cid_bytes.len(),
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(
                env,
                buffer,
                "SoraFS governance DAG block validation",
            )
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_validate_governance_dag_head_chain_json(
    env: &mut JNIEnv<'_>,
    head: JByteArray<'_>,
    head_label: JByteArray<'_>,
    blocks: JObjectArray<'_>,
    block_labels: JObjectArray<'_>,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let maximum_blocks = CONNECT_NORITO_SORAFS_REFERENCE_GOVERNANCE_DAG_MAX_BLOCKS_V1 as usize;
        let maximum_input = CONNECT_NORITO_SORAFS_REFERENCE_MAX_INPUT_BYTES_V1 as usize;
        let maximum_label = CONNECT_NORITO_SORAFS_REFERENCE_MAX_LABEL_BYTES_V1 as usize;
        let head_bytes = read_java_sorafs_reference_byte_array(env, &head, "head", maximum_input)?;
        let head_label_bytes =
            read_java_sorafs_reference_byte_array(env, &head_label, "headLabel", maximum_label)?;
        let block_bytes = read_java_sorafs_reference_byte_array_vector(
            env,
            &blocks,
            "blocks",
            None,
            maximum_blocks,
            maximum_input,
        )?;
        let block_label_bytes = read_java_sorafs_reference_byte_array_vector(
            env,
            &block_labels,
            "blockLabels",
            Some(block_bytes.len()),
            maximum_blocks,
            maximum_label,
        )?;
        let mut aggregate_bytes = head_bytes
            .len()
            .checked_add(head_label_bytes.len())
            .ok_or_else(|| {
                "governance DAG head-chain aggregate input length overflowed".to_owned()
            })?;
        let mut descriptors = Vec::with_capacity(block_bytes.len());
        for (block, label) in block_bytes.iter().zip(&block_label_bytes) {
            aggregate_bytes = aggregate_bytes
                .checked_add(block.len())
                .and_then(|total| total.checked_add(label.len()))
                .ok_or_else(|| {
                    "governance DAG head-chain aggregate input length overflowed".to_owned()
                })?;
            if aggregate_bytes > maximum_input {
                return Err(format!(
                    "governance DAG head-chain inputs must total at most {maximum_input} bytes"
                ));
            }
            descriptors.push(sorafs_ffi::SorafsReferenceFfiInput {
                bytes_ptr: block.as_ptr(),
                bytes_len: block.len(),
                label_ptr: label.as_ptr(),
                label_len: label.len(),
            });
        }
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_ffi::sorafs_reference_validate_governance_dag_head_chain_json(
                head_bytes.as_ptr(),
                head_bytes.len(),
                head_label_bytes.as_ptr(),
                head_label_bytes.len(),
                descriptors.as_ptr(),
                descriptors.len(),
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(
                env,
                buffer,
                "SoraFS governance DAG head-chain validation",
            )
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_validate_fixture_bundle_json(
    env: &mut JNIEnv<'_>,
    kinds: JByteArray<'_>,
    payloads: JObjectArray<'_>,
    labels: JObjectArray<'_>,
    now: jlong,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let maximum_payloads = CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_MAX_PAYLOADS_V1 as usize;
        let maximum_bytes = CONNECT_NORITO_SORAFS_REFERENCE_BUNDLE_MAX_TOTAL_BYTES_V1 as usize;
        let maximum_label = CONNECT_NORITO_SORAFS_REFERENCE_MAX_LABEL_BYTES_V1 as usize;
        let kind_bytes =
            read_java_sorafs_reference_byte_array(env, &kinds, "kinds", maximum_payloads)?;
        if kind_bytes.is_empty() {
            return Err(format!("kinds must contain 1..{maximum_payloads} entries"));
        }
        let payload_bytes = read_java_sorafs_reference_byte_array_vector(
            env,
            &payloads,
            "payloads",
            Some(kind_bytes.len()),
            maximum_payloads,
            maximum_bytes,
        )?;
        let label_bytes = read_java_sorafs_reference_byte_array_vector(
            env,
            &labels,
            "labels",
            Some(kind_bytes.len()),
            maximum_payloads,
            maximum_label,
        )?;
        let mut aggregate_bytes = 0usize;
        let mut descriptors = Vec::with_capacity(kind_bytes.len());
        for ((kind, payload), label) in kind_bytes
            .iter()
            .copied()
            .zip(&payload_bytes)
            .zip(&label_bytes)
        {
            aggregate_bytes = aggregate_bytes
                .checked_add(payload.len())
                .and_then(|total| total.checked_add(label.len()))
                .ok_or_else(|| "fixture-bundle aggregate input length overflowed".to_owned())?;
            if aggregate_bytes > maximum_bytes {
                return Err(format!(
                    "fixture-bundle inputs must total at most {maximum_bytes} bytes"
                ));
            }
            descriptors.push(sorafs_ffi::SorafsReferenceFfiBundlePayload {
                kind: u32::from(kind),
                bytes_ptr: payload.as_ptr(),
                bytes_len: payload.len(),
                label_ptr: label.as_ptr(),
                label_len: label.len(),
            });
        }
        let now = java_sorafs_reference_generated_at(now)?;
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_ffi::sorafs_reference_validate_bundle_json(
                descriptors.as_ptr(),
                descriptors.len(),
                now,
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(env, buffer, "SoraFS fixture-bundle validation")
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_sign_orderbook_payload(
    env: &mut JNIEnv<'_>,
    kind: jint,
    payload: JByteArray<'_>,
    private_key: JByteArray<'_>,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let payload_bytes = read_java_byte_array(env, &payload, "noritoBytes")
            .ok_or_else(|| "invalid orderbook payload bytes".to_owned())?;
        let private_key_bytes = Zeroizing::new(
            read_java_byte_array(env, &private_key, "privateKey")
                .ok_or_else(|| "invalid orderbook private key bytes".to_owned())?,
        );
        let kind = u32::try_from(kind).map_err(|_| "kind must be non-negative".to_owned())?;
        let kind = sorafs_reference_orderbook_kind_from_bridge(kind)
            .map_err(|_| "unsupported orderbook payload kind".to_owned())?;
        let signed = sign_orderbook_payload_bytes_ed25519_v1(
            kind,
            &payload_bytes,
            private_key_bytes.as_slice(),
        )
        .map_err(|err| err.to_string())?;
        java_byte_array_raw(env, &signed)
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_derive_orderbook_order_id(
    env: &mut JNIEnv<'_>,
    owner_account: JByteArray<'_>,
    nonce: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let owner_account = java_sorafs_orderbook_non_empty(
            read_java_byte_array(env, &owner_account, "ownerAccount")
                .ok_or_else(|| "invalid ownerAccount bytes".to_owned())?,
            "ownerAccount",
        )?;
        let nonce = java_sorafs_orderbook_u64(nonce, "nonce")?;
        if nonce == 0 {
            return Err("nonce must be positive".to_owned());
        }
        let order_id = derive_orderbook_order_id_v1(&owner_account, nonce);
        java_byte_array_raw(env, &order_id)
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_orderbook_u64(value: jlong, field: &str) -> Result<u64, String> {
    u64::try_from(value).map_err(|_| format!("{field} must be non-negative"))
}

fn java_sorafs_orderbook_fee_bps(value: jint, field: &str) -> Result<u16, String> {
    u16::try_from(value).map_err(|_| format!("{field} must fit in u16 basis points"))
}

fn java_sorafs_orderbook_fixed32(bytes: Vec<u8>, field: &str) -> Result<[u8; 32], String> {
    if bytes.len() != 32 {
        return Err(format!("{field} must be 32 bytes"));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn java_sorafs_orderbook_provider_id(bytes: Vec<u8>) -> Result<Option<[u8; 32]>, String> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let provider_id = java_sorafs_orderbook_fixed32(bytes, "providerId")?;
    if provider_id == [0; 32] {
        return Err("providerId must not be all zero".to_owned());
    }
    Ok(Some(provider_id))
}

fn java_sorafs_orderbook_non_empty(bytes: Vec<u8>, field: &str) -> Result<Vec<u8>, String> {
    if bytes.is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    if bytes.len() > ORDERBOOK_OWNER_ACCOUNT_MAX_BYTES_V1 {
        return Err(format!(
            "{field} must be at most {ORDERBOOK_OWNER_ACCOUNT_MAX_BYTES_V1} bytes"
        ));
    }
    Ok(bytes)
}

fn java_sorafs_orderbook_xor_quantity(bytes: Vec<u8>, field: &str) -> Result<XorQuantity, String> {
    sorafs_xor_quantity_from_bytes(&bytes)
        .map_err(|_| format!("{field} must be a canonical non-negative XOR quantity"))
}

fn java_sorafs_reference_build_signed_orderbook_order_request(
    env: &mut JNIEnv<'_>,
    inputs: JavaSorafsOrderbookOrderRequestArrays<'_>,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let private_key_bytes = Zeroizing::new(
            read_java_byte_array(env, &inputs.private_key, "privateKey")
                .ok_or_else(|| "invalid orderbook private key bytes".to_owned())?,
        );
        let supplied_order_id = java_sorafs_orderbook_fixed32(
            read_java_byte_array(env, &inputs.order_id, "orderId")
                .ok_or_else(|| "invalid orderId bytes".to_owned())?,
            "orderId",
        )?;
        let owner_account = java_sorafs_orderbook_non_empty(
            read_java_byte_array(env, &inputs.owner_account, "ownerAccount")
                .ok_or_else(|| "invalid ownerAccount bytes".to_owned())?,
            "ownerAccount",
        )?;
        let provider_id = java_sorafs_orderbook_provider_id(
            read_java_byte_array(env, &inputs.provider_id, "providerId")
                .ok_or_else(|| "invalid providerId bytes".to_owned())?,
        )?;
        let nonce = java_sorafs_orderbook_u64(inputs.nonce, "nonce")?;
        let expected_order_id = derive_orderbook_order_id_v1(&owner_account, nonce);
        if supplied_order_id != expected_order_id {
            return Err(format!(
                "orderId must equal the canonical owner-and-nonce derivation {}",
                hex::encode(expected_order_id)
            ));
        }
        let fields = OrderbookOrderRequestFieldsV1 {
            side: sorafs_orderbook_side_from_bridge(
                u32::try_from(inputs.side).map_err(|_| "side must be non-negative".to_owned())?,
            )
            .map_err(|_| "unsupported orderbook side".to_owned())?,
            tier: sorafs_orderbook_tier_from_bridge(
                u32::try_from(inputs.tier).map_err(|_| "tier must be non-negative".to_owned())?,
            )
            .map_err(|_| "unsupported orderbook tier".to_owned())?,
            price_per_gib: java_sorafs_orderbook_xor_quantity(
                read_java_byte_array(env, &inputs.price_per_gib, "pricePerGib")
                    .ok_or_else(|| "invalid pricePerGib bytes".to_owned())?,
                "pricePerGib",
            )?,
            quantity_gib: java_sorafs_orderbook_u64(inputs.quantity_gib, "quantityGib")?,
            remaining_gib: java_sorafs_orderbook_u64(inputs.remaining_gib, "remainingGib")?,
            owner_account,
            provider_id,
            expiry_unix: java_sorafs_orderbook_u64(inputs.expiry_unix, "expiryUnix")?,
            nonce,
            maker_fee_bps: java_sorafs_orderbook_fee_bps(inputs.maker_fee_bps, "makerFeeBps")?,
            taker_fee_bps: java_sorafs_orderbook_fee_bps(inputs.taker_fee_bps, "takerFeeBps")?,
        };
        let signed = build_signed_orderbook_order_request_bytes_ed25519_v1(
            fields,
            private_key_bytes.as_slice(),
        )
        .map_err(|err| err.to_string())?;
        java_byte_array_raw(env, &signed)
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

struct JavaSorafsOrderbookOrderRequestArrays<'a> {
    order_id: JByteArray<'a>,
    side: jint,
    tier: jint,
    price_per_gib: JByteArray<'a>,
    quantity_gib: jlong,
    remaining_gib: jlong,
    owner_account: JByteArray<'a>,
    provider_id: JByteArray<'a>,
    expiry_unix: jlong,
    nonce: jlong,
    maker_fee_bps: jint,
    taker_fee_bps: jint,
    private_key: JByteArray<'a>,
}

fn java_sorafs_reference_build_signed_orderbook_order_cancel(
    env: &mut JNIEnv<'_>,
    order_id: JByteArray<'_>,
    owner_account: JByteArray<'_>,
    reason: jint,
    nonce: jlong,
    private_key: JByteArray<'_>,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let private_key_bytes = Zeroizing::new(
            read_java_byte_array(env, &private_key, "privateKey")
                .ok_or_else(|| "invalid orderbook private key bytes".to_owned())?,
        );
        let fields = OrderbookOrderCancelFieldsV1 {
            order_id: java_sorafs_orderbook_fixed32(
                read_java_byte_array(env, &order_id, "orderId")
                    .ok_or_else(|| "invalid orderId bytes".to_owned())?,
                "orderId",
            )?,
            owner_account: java_sorafs_orderbook_non_empty(
                read_java_byte_array(env, &owner_account, "ownerAccount")
                    .ok_or_else(|| "invalid ownerAccount bytes".to_owned())?,
                "ownerAccount",
            )?,
            reason: sorafs_orderbook_cancel_reason_from_bridge(
                u32::try_from(reason).map_err(|_| "reason must be non-negative".to_owned())?,
            )
            .map_err(|_| "unsupported orderbook cancel reason".to_owned())?,
            nonce: java_sorafs_orderbook_u64(nonce, "nonce")?,
        };
        let signed = build_signed_orderbook_order_cancel_bytes_ed25519_v1(
            fields,
            private_key_bytes.as_slice(),
        )
        .map_err(|err| err.to_string())?;
        java_byte_array_raw(env, &signed)
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_build_signed_orderbook_settlement_receipt(
    env: &mut JNIEnv<'_>,
    inputs: JavaSorafsOrderbookSettlementReceiptArrays<'_>,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let private_key_bytes = Zeroizing::new(
            read_java_byte_array(env, &inputs.private_key, "privateKey")
                .ok_or_else(|| "invalid orderbook private key bytes".to_owned())?,
        );
        let fields = OrderbookSettlementReceiptFieldsV1 {
            receipt_id: java_sorafs_orderbook_fixed32(
                read_java_byte_array(env, &inputs.receipt_id, "receiptId")
                    .ok_or_else(|| "invalid receiptId bytes".to_owned())?,
                "receiptId",
            )?,
            channel_id: java_sorafs_orderbook_fixed32(
                read_java_byte_array(env, &inputs.channel_id, "channelId")
                    .ok_or_else(|| "invalid channelId bytes".to_owned())?,
                "channelId",
            )?,
            trade_id: java_sorafs_orderbook_fixed32(
                read_java_byte_array(env, &inputs.trade_id, "tradeId")
                    .ok_or_else(|| "invalid tradeId bytes".to_owned())?,
                "tradeId",
            )?,
            range_start: java_sorafs_orderbook_u64(inputs.range_start, "rangeStart")?,
            range_end: java_sorafs_orderbook_u64(inputs.range_end, "rangeEnd")?,
            chunk_hash: java_sorafs_orderbook_fixed32(
                read_java_byte_array(env, &inputs.chunk_hash, "chunkHash")
                    .ok_or_else(|| "invalid chunkHash bytes".to_owned())?,
                "chunkHash",
            )?,
            bytes_delivered: java_sorafs_orderbook_u64(inputs.bytes_delivered, "bytesDelivered")?,
            xor_debited: java_sorafs_orderbook_xor_quantity(
                read_java_byte_array(env, &inputs.xor_debited, "xorDebited")
                    .ok_or_else(|| "invalid xorDebited bytes".to_owned())?,
                "xorDebited",
            )?,
            provider_credit: java_sorafs_orderbook_xor_quantity(
                read_java_byte_array(env, &inputs.provider_credit, "providerCredit")
                    .ok_or_else(|| "invalid providerCredit bytes".to_owned())?,
                "providerCredit",
            )?,
            fee_amount: java_sorafs_orderbook_xor_quantity(
                read_java_byte_array(env, &inputs.fee_amount, "feeAmount")
                    .ok_or_else(|| "invalid feeAmount bytes".to_owned())?,
                "feeAmount",
            )?,
            issued_at_unix: java_sorafs_orderbook_u64(inputs.issued_at_unix, "issuedAtUnix")?,
        };
        let signed = build_signed_orderbook_settlement_receipt_bytes_ed25519_v1(
            fields,
            private_key_bytes.as_slice(),
        )
        .map_err(|err| err.to_string())?;
        java_byte_array_raw(env, &signed)
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

struct JavaSorafsOrderbookSettlementReceiptArrays<'a> {
    receipt_id: JByteArray<'a>,
    channel_id: JByteArray<'a>,
    trade_id: JByteArray<'a>,
    range_start: jlong,
    range_end: jlong,
    chunk_hash: JByteArray<'a>,
    bytes_delivered: jlong,
    xor_debited: JByteArray<'a>,
    provider_credit: JByteArray<'a>,
    fee_amount: JByteArray<'a>,
    issued_at_unix: jlong,
    private_key: JByteArray<'a>,
}

fn java_sorafs_reference_validate_pdp_payload_json(
    env: &mut JNIEnv<'_>,
    kind: jint,
    payload: JByteArray<'_>,
    label: JByteArray<'_>,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let payload_bytes = read_java_byte_array(env, &payload, "noritoBytes")
            .ok_or_else(|| "invalid PDP payload bytes".to_owned())?;
        let label_bytes = read_java_byte_array(env, &label, "label")
            .ok_or_else(|| "invalid PDP label bytes".to_owned())?;
        let kind = u32::try_from(kind).map_err(|_| "kind must be non-negative".to_owned())?;
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_reference_validate_pdp_payload_buffer(
                kind,
                payload_bytes.as_ptr(),
                payload_bytes.len() as c_ulong,
                label_bytes.as_ptr(),
                label_bytes.len() as c_ulong,
                generated_at,
            )
        };
        unsafe { java_sorafs_buffer_to_array(env, buffer, "SoraFS PDP validation") }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_validate_pdp_commitment_challenge_json(
    env: &mut JNIEnv<'_>,
    commitment: JByteArray<'_>,
    commitment_label: JByteArray<'_>,
    challenge: JByteArray<'_>,
    challenge_label: JByteArray<'_>,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let commitment_bytes = read_java_byte_array(env, &commitment, "commitment")
            .ok_or_else(|| "invalid PDP commitment bytes".to_owned())?;
        let commitment_label_bytes =
            read_java_byte_array(env, &commitment_label, "commitmentLabel")
                .ok_or_else(|| "invalid PDP commitment label bytes".to_owned())?;
        let challenge_bytes = read_java_byte_array(env, &challenge, "challenge")
            .ok_or_else(|| "invalid PDP challenge bytes".to_owned())?;
        let challenge_label_bytes =
            read_java_byte_array(env, &challenge_label, "challengeLabel")
                .ok_or_else(|| "invalid PDP challenge label bytes".to_owned())?;
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_ffi::sorafs_reference_validate_pdp_commitment_challenge_json(
                commitment_bytes.as_ptr(),
                commitment_bytes.len(),
                commitment_label_bytes.as_ptr(),
                commitment_label_bytes.len(),
                challenge_bytes.as_ptr(),
                challenge_bytes.len(),
                challenge_label_bytes.as_ptr(),
                challenge_label_bytes.len(),
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(
                env,
                buffer,
                "SoraFS PDP commitment/challenge validation",
            )
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_sorafs_reference_validate_pdp_challenge_proof_json(
    env: &mut JNIEnv<'_>,
    challenge: JByteArray<'_>,
    challenge_label: JByteArray<'_>,
    proof: JByteArray<'_>,
    proof_label: JByteArray<'_>,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let challenge_bytes = read_java_byte_array(env, &challenge, "challenge")
            .ok_or_else(|| "invalid PDP challenge bytes".to_owned())?;
        let challenge_label_bytes =
            read_java_byte_array(env, &challenge_label, "challengeLabel")
                .ok_or_else(|| "invalid PDP challenge label bytes".to_owned())?;
        let proof_bytes = read_java_byte_array(env, &proof, "proof")
            .ok_or_else(|| "invalid PDP proof bytes".to_owned())?;
        let proof_label_bytes = read_java_byte_array(env, &proof_label, "proofLabel")
            .ok_or_else(|| "invalid PDP proof label bytes".to_owned())?;
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_ffi::sorafs_reference_validate_pdp_challenge_proof_json(
                challenge_bytes.as_ptr(),
                challenge_bytes.len(),
                challenge_label_bytes.as_ptr(),
                challenge_label_bytes.len(),
                proof_bytes.as_ptr(),
                proof_bytes.len(),
                proof_label_bytes.as_ptr(),
                proof_label_bytes.len(),
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(
                env,
                buffer,
                "SoraFS PDP challenge/proof validation",
            )
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

struct JavaSorafsPdpBundleArrays<'local> {
    commitment: JByteArray<'local>,
    commitment_label: JByteArray<'local>,
    challenge: JByteArray<'local>,
    challenge_label: JByteArray<'local>,
    proof: JByteArray<'local>,
    proof_label: JByteArray<'local>,
}

fn java_sorafs_reference_validate_pdp_bundle_json(
    env: &mut JNIEnv<'_>,
    arrays: JavaSorafsPdpBundleArrays<'_>,
    generated_at: jlong,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, String> {
        let commitment_bytes = read_java_byte_array(env, &arrays.commitment, "commitment")
            .ok_or_else(|| "invalid PDP commitment bytes".to_owned())?;
        let commitment_label_bytes =
            read_java_byte_array(env, &arrays.commitment_label, "commitmentLabel")
                .ok_or_else(|| "invalid PDP commitment label bytes".to_owned())?;
        let challenge_bytes = read_java_byte_array(env, &arrays.challenge, "challenge")
            .ok_or_else(|| "invalid PDP challenge bytes".to_owned())?;
        let challenge_label_bytes =
            read_java_byte_array(env, &arrays.challenge_label, "challengeLabel")
                .ok_or_else(|| "invalid PDP challenge label bytes".to_owned())?;
        let proof_bytes = read_java_byte_array(env, &arrays.proof, "proof")
            .ok_or_else(|| "invalid PDP proof bytes".to_owned())?;
        let proof_label_bytes = read_java_byte_array(env, &arrays.proof_label, "proofLabel")
            .ok_or_else(|| "invalid PDP proof label bytes".to_owned())?;
        let generated_at = java_sorafs_reference_generated_at(generated_at)?;
        let buffer = unsafe {
            sorafs_ffi::sorafs_reference_validate_pdp_json(
                commitment_bytes.as_ptr(),
                commitment_bytes.len(),
                commitment_label_bytes.as_ptr(),
                commitment_label_bytes.len(),
                challenge_bytes.as_ptr(),
                challenge_bytes.len(),
                challenge_label_bytes.as_ptr(),
                challenge_label_bytes.len(),
                proof_bytes.as_ptr(),
                proof_bytes.len(),
                proof_label_bytes.as_ptr(),
                proof_label_bytes.len(),
                generated_at,
            )
        };
        unsafe {
            java_sorafs_buffer_to_array(env, buffer, "SoraFS PDP bundle validation")
        }
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, ptr::null_mut())
}

fn java_algorithm_from_code(algorithm_code: jint) -> Result<Algorithm, String> {
    let checked_code = u8::try_from(algorithm_code)
        .map_err(|_| format!("unsupported signing algorithm code: {algorithm_code}"))?;
    parse_algorithm_code(checked_code)
        .map_err(|_| format!("unsupported signing algorithm code: {algorithm_code}"))
}

fn java_zk_asset_mode_from_code(mode_code: jint) -> Result<zk::ZkAssetMode, String> {
    let checked_code = u8::try_from(mode_code).map_err(|_| "invalid mode".to_owned())?;
    parse_zk_asset_mode(checked_code).map_err(|_| "invalid mode".to_owned())
}

fn java_public_key_from_private_bytes(
    algorithm_code: jint,
    private_key: &[u8],
) -> Result<Vec<u8>, String> {
    let algorithm = java_algorithm_from_code(algorithm_code)?;
    let private_key = parse_private_key_with_algorithm(private_key, algorithm)
        .map_err(|_| "invalid private key bytes".to_string())?;
    let key_pair = KeyPair::from_private_key(private_key)
        .map_err(|_| "failed to derive public key".to_string())?;
    key_pair
        .public_key()
        .try_to_bytes()
        .map(|(_algorithm, payload)| payload.to_vec())
        .map_err(|_| "failed to extract public key bytes".to_string())
}

fn java_keypair_from_seed_bytes(
    algorithm_code: jint,
    seed: &[u8],
) -> Result<(Zeroizing<Vec<u8>>, Vec<u8>), String> {
    let algorithm = java_algorithm_from_code(algorithm_code)?;
    let key_pair = KeyPair::try_from_seed(seed.to_vec(), algorithm)
        .map_err(|err| format!("failed to derive key pair: {err}"))?;
    let (public_key, private_key) = key_pair.into_parts();
    let public_bytes = public_key
        .try_to_bytes()
        .map(|(_algorithm, payload)| payload.to_vec())
        .map_err(|_| "failed to extract public key bytes".to_string())?;
    Ok((Zeroizing::new(private_key.to_bytes().1), public_bytes))
}

fn java_sign_detached_bytes(
    algorithm_code: jint,
    private_key: &[u8],
    message: &[u8],
) -> Result<Vec<u8>, String> {
    let algorithm = java_algorithm_from_code(algorithm_code)?;
    let private_key = parse_private_key_with_algorithm(private_key, algorithm)
        .map_err(|_| "invalid private key bytes".to_string())?;
    Signature::try_new(&private_key, message)
        .map(|signature| signature.payload().to_vec())
        .map_err(|err| format!("failed to sign message: {err}"))
}

fn java_verify_detached_bytes(
    algorithm_code: jint,
    public_key: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<bool, String> {
    let algorithm = java_algorithm_from_code(algorithm_code)?;
    let public_key = PublicKey::from_bytes(algorithm, public_key)
        .map_err(|_| "invalid public key bytes".to_string())?;
    let signature = match connect_signature_from_algorithm_bytes(algorithm, signature) {
        Some(signature) => signature,
        None => return Ok(false),
    };
    match signature.verify(&public_key, message) {
        Ok(()) => Ok(true),
        Err(CryptoError::BadSignature) => Ok(false),
        Err(_) => Err("signature verification failed".to_string()),
    }
}

fn java_text_array(
    env: &mut JNIEnv<'_>,
    array: &JByteArray<'_>,
    context: &str,
) -> Result<String, String> {
    let mut bytes = read_java_byte_array(env, array, context)
        .ok_or_else(|| format!("invalid {context} bytes"))?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) if !text.trim().is_empty() && text.trim() == text => text.to_owned(),
        Ok(_) => {
            bytes.fill(0);
            return Err(format!(
                "{context} must be non-empty without surrounding whitespace"
            ));
        }
        Err(_) => {
            bytes.fill(0);
            return Err(format!("{context} must be UTF-8"));
        }
    };
    bytes.fill(0);
    Ok(text)
}

fn java_optional_text_array(
    env: &mut JNIEnv<'_>,
    array: &JByteArray<'_>,
    present: jboolean,
    context: &str,
) -> Result<Option<String>, String> {
    if present == 0 {
        return Ok(None);
    }
    java_text_array(env, array, context).map(Some)
}

fn java_fee_payment_intent(
    env: &mut JNIEnv<'_>,
    fee_payment_json: &JByteArray<'_>,
) -> Result<FeePaymentIntent, String> {
    let mut bytes = read_java_byte_array(env, fee_payment_json, "feePaymentJson")
        .ok_or_else(|| "invalid feePaymentJson bytes".to_owned())?;
    let result = java_fee_payment_intent_from_json(&bytes);
    bytes.fill(0);
    result
}

fn java_fee_payment_intent_from_json(bytes: &[u8]) -> Result<FeePaymentIntent, String> {
    let intent = norito::json::from_slice::<FeePaymentIntent>(bytes)
        .map_err(|err| format!("feePaymentJson must be canonical Norito JSON: {err}"))?;
    intent
        .validate()
        .map_err(|err| format!("invalid feePayment: {err}"))?;
    Ok(intent)
}

fn java_fixed_array<const N: usize>(
    env: &mut JNIEnv<'_>,
    array: &JByteArray<'_>,
    context: &str,
) -> Result<[u8; N], String> {
    let bytes =
        read_java_byte_array(env, array, context).ok_or_else(|| format!("invalid {context}"))?;
    if bytes.len() != N {
        return Err(format!("{context} must be exactly {N} bytes"));
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn java_fixed_32_chunks(
    bytes: &[u8],
    require_non_empty: bool,
    context: &str,
) -> Result<Vec<[u8; 32]>, String> {
    if bytes.is_empty() {
        if require_non_empty {
            return Err(format!("{context} must contain at least one 32-byte entry"));
        }
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(32) {
        return Err(format!("{context} length must be a multiple of 32 bytes"));
    }
    Ok(bytes
        .chunks_exact(32)
        .map(|chunk| {
            let mut out = [0u8; 32];
            out.copy_from_slice(chunk);
            out
        })
        .collect())
}

fn java_optional_root_hint(bytes: &[u8]) -> Result<Option<[u8; 32]>, String> {
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() != 32 {
        return Err("rootHint must be exactly 32 bytes when provided".to_owned());
    }
    let mut root = [0u8; 32];
    root.copy_from_slice(bytes);
    Ok(Some(root))
}

fn java_verifying_key_id(
    value: Option<String>,
    context: &str,
) -> Result<Option<VerifyingKeyId>, String> {
    value
        .map(|text| {
            parse_verifying_key_id_value(&text)
                .map_err(|_| format!("{context} must use backend:name syntax"))
        })
        .transpose()
}

fn java_private_key(
    algorithm_code: jint,
    private_key: &JByteArray<'_>,
    env: &mut JNIEnv<'_>,
) -> Result<PrivateKey, String> {
    let algorithm = java_algorithm_from_code(algorithm_code)?;
    let mut private_bytes = read_java_byte_array(env, private_key, "privateKey")
        .ok_or_else(|| "invalid private key bytes".to_owned())?;
    let key = parse_private_key_with_algorithm(&private_bytes, algorithm)
        .map_err(|_| "invalid private key bytes".to_owned());
    private_bytes.fill(0);
    key
}

fn java_signed_instruction_arrays(
    env: &mut JNIEnv<'_>,
    algorithm_code: jint,
    chain_id: ChainId,
    authority: AccountId,
    timing: (u64, jlong, jboolean),
    credentials: (&JByteArray<'_>, &JByteArray<'_>),
    instruction: InstructionBox,
) -> Result<jobjectArray, String> {
    let private_key = java_private_key(algorithm_code, credentials.0, env)?;
    let ttl = parse_ttl(timing.1 as u64, timing.2 != 0)
        .map_err(|_| "invalid ttlMs".to_owned())?;
    let fee_payment = java_fee_payment_intent(env, credentials.1)?;
    let (signed, hash) = encode_instruction_transaction(
        chain_id,
        authority,
        timing.0,
        ttl,
        fee_payment,
        private_key,
        instruction,
    )
    .map_err(|err| format!("failed to encode signed transaction ({})", err.code()))?;
    java_byte_array_pair(env, &signed, &hash)
}

fn java_byte_array_pair(
    env: &mut JNIEnv<'_>,
    first: &[u8],
    second: &[u8],
) -> Result<jobjectArray, String> {
    let signed_array = env
        .byte_array_from_slice(first)
        .map_err(|err| err.to_string())?;
    let hash_array = env
        .byte_array_from_slice(second)
        .map_err(|err| err.to_string())?;
    let byte_array_class = env.find_class("[B").map_err(|err| err.to_string())?;
    let array = env
        .new_object_array(2, byte_array_class, JObject::null())
        .map_err(|err| err.to_string())?;
    env.set_object_array_element(&array, 0, &signed_array)
        .map_err(|err| err.to_string())?;
    env.set_object_array_element(&array, 1, &hash_array)
        .map_err(|err| err.to_string())?;
    Ok(array.into_raw())
}

fn java_native_kagemusha_artifact_finish_v4(
    env: &mut JNIEnv<'_>,
    handle: jlong,
    cancel: bool,
) {
    let result = (|| -> Result<(), String> {
        let handle = java_positive_u64(handle, "Kagemusha V4 artifact handle must be positive")?;
        let status = if cancel {
            connect_norito_kagemusha_recursive_spend_artifact_cancel_v4(handle)
        } else {
            connect_norito_kagemusha_recursive_spend_artifact_finalize_v4(handle)
        };
        if status == 0 {
            Ok(())
        } else {
            let operation = if cancel { "cancel" } else { "finalize" };
            Err(format!(
                "Kagemusha V4 artifact {operation} rejected with native status {status}"
            ))
        }
    })();
    if let Err(message) = result {
        throw_java_illegal_state(env, message);
    }
}

#[cfg(feature = "kagemusha-candidate-evidence-lab")]
jni_platform_items! {
fn java_native_kagemusha_candidate_lab_artifact_begin_v4(
    env: &mut JNIEnv<'_>,
    candidate_norito: JByteArray<'_>,
    candidate_sha256: JByteArray<'_>,
    artifact_sha256: JByteArray<'_>,
) -> jlong {
    let result = (|| -> Result<jlong, String> {
        let candidate = read_java_byte_array_bounded(
            env,
            &candidate_norito,
            "candidateRecordNorito",
            KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha candidate record bytes".to_owned())?;
        let candidate_digest = read_java_byte_array_bounded(
            env,
            &candidate_sha256,
            "candidateRecordSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .filter(|digest| digest.len() == KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4)
        .ok_or_else(|| "candidateRecordSha256 must contain 32 bytes".to_owned())?;
        let artifact_digest = read_java_byte_array_bounded(
            env,
            &artifact_sha256,
            "artifactSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .filter(|digest| digest.len() == KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4)
        .ok_or_else(|| "artifactSha256 must contain 32 bytes".to_owned())?;
        let mut handle = 0_u64;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_begin_v4(
                candidate.as_ptr(),
                c_ulong::try_from(candidate.len())
                    .map_err(|_| "candidate record exceeds native range".to_owned())?,
                candidate_digest.as_ptr(),
                32,
                artifact_digest.as_ptr(),
                32,
                &mut handle,
            )
        };
        if status != 0 || handle == 0 {
            return Err(format!(
                "candidate-lab artifact begin rejected with native status {status}"
            ));
        }
        i64::try_from(handle).map_err(|_| "candidate-lab handle exceeds JNI range".to_owned())
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, 0)
}

fn java_native_kagemusha_candidate_lab_artifact_finish_v4(
    env: &mut JNIEnv<'_>,
    handle: jlong,
    cancel: bool,
) {
    let result = (|| -> Result<(), String> {
        let handle = java_positive_u64(handle, "candidate-lab artifact handle must be positive")?;
        let status = if cancel {
            connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_cancel_v4(handle)
        } else {
            connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_finalize_v4(handle)
        };
        if status == 0 {
            Ok(())
        } else {
            let operation = if cancel { "cancel" } else { "finalize" };
            Err(format!(
                "candidate-lab artifact {operation} rejected with native status {status}"
            ))
        }
    })();
    if let Err(message) = result {
        throw_java_illegal_state(env, message);
    }
}

}

const KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V2: usize =
    KAGEMUSHA_PEER_MAX_V2;
const KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V4: usize =
    KAGEMUSHA_PEER_MAX_V4;
const KAGEMUSHA_JNI_LIFECYCLE_RESULT_MAX_BYTES_V4: usize =
    KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4;

enum JavaKagemushaLifecycleFailure {
    Invalid(String),
    Unavailable(String),
}

fn java_kagemusha_lifecycle_status(label: &str, status: c_int) -> JavaKagemushaLifecycleFailure {
    match status {
        ERR_KAGEMUSHA_PROVE => JavaKagemushaLifecycleFailure::Invalid(format!(
            "Kagemusha {label} request or proof binding was rejected"
        )),
        ERR_KAGEMUSHA_BUSY => JavaKagemushaLifecycleFailure::Unavailable(format!(
            "Kagemusha {label} is busy; retry after the active proof completes"
        )),
        ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE => JavaKagemushaLifecycleFailure::Unavailable(
            format!("Kagemusha {label} V4 proof backend is unavailable"),
        ),
        ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_ARTIFACT => {
            JavaKagemushaLifecycleFailure::Unavailable(format!(
                "Kagemusha {label} V4 artifact set is unavailable or does not match the request"
            ))
        }
        _ => JavaKagemushaLifecycleFailure::Unavailable(format!(
            "Kagemusha {label} failed with native status {status}"
        )),
    }
}

fn java_native_kagemusha_lifecycle_archive_bounded(
    env: &mut JNIEnv<'_>,
    request_norito: JByteArray<'_>,
    label: &str,
    request_max_bytes: usize,
    result_max_bytes: usize,
    invoke: &mut dyn FnMut(*const c_uchar, c_ulong, *mut *mut c_uchar, *mut c_ulong) -> c_int,
) -> jbyteArray {
    let result = (|| -> Result<jbyteArray, JavaKagemushaLifecycleFailure> {
        let _permit = try_preacquire_kagemusha_heavy_proof_permit_v4()
            .map_err(|error| java_kagemusha_lifecycle_status(label, error.code()))?;
        let request = Zeroizing::new(
            read_java_byte_array_bounded(env, &request_norito, "requestNorito", request_max_bytes)
                .ok_or_else(|| {
                    JavaKagemushaLifecycleFailure::Invalid(format!(
                        "Kagemusha {label} request must be a byte array"
                    ))
                })?,
        );
        let request_len = c_ulong::try_from(request.len()).map_err(|_| {
            JavaKagemushaLifecycleFailure::Invalid(format!(
                "Kagemusha {label} request length exceeds the native range"
            ))
        })?;
        let mut output = std::ptr::null_mut();
        let mut output_len = 0;
        let status = invoke(request.as_ptr(), request_len, &mut output, &mut output_len);
        if status != 0 {
            if !output.is_null() {
                connect_norito_free(output);
            }
            return Err(java_kagemusha_lifecycle_status(label, status));
        }
        let output_length = usize::try_from(output_len).map_err(|_| {
            if !output.is_null() {
                connect_norito_free(output);
            }
            JavaKagemushaLifecycleFailure::Unavailable(format!(
                "Kagemusha {label} result length exceeds the JVM range"
            ))
        })?;
        if output.is_null() || output_length == 0 || output_length > result_max_bytes {
            if !output.is_null() {
                connect_norito_free(output);
            }
            return Err(JavaKagemushaLifecycleFailure::Unavailable(format!(
                "Kagemusha {label} returned an invalid result archive"
            )));
        }
        let java_archive = unsafe {
            let bytes = std::slice::from_raw_parts(output, output_length);
            env.byte_array_from_slice(bytes)
        };
        connect_norito_free(output);
        java_archive
            .map(JByteArray::into_raw)
            .map_err(|error| {
                JavaKagemushaLifecycleFailure::Unavailable(format!(
                    "Kagemusha {label} result could not be copied to the JVM: {error}"
                ))
            })
    })();
    match result {
        Ok(archive) => archive,
        Err(JavaKagemushaLifecycleFailure::Invalid(message)) => {
            throw_java_illegal_argument(env, message);
            std::ptr::null_mut()
        }
        Err(JavaKagemushaLifecycleFailure::Unavailable(message)) => {
            throw_java_illegal_state(env, message);
            std::ptr::null_mut()
        }
    }
}

fn java_native_kagemusha_lifecycle_archive_v4(
    env: &mut JNIEnv<'_>,
    request_norito: JByteArray<'_>,
    label: &str,
    request_max_bytes: usize,
    invoke: &mut dyn FnMut(*const c_uchar, c_ulong, *mut *mut c_uchar, *mut c_ulong) -> c_int,
) -> jbyteArray {
    java_native_kagemusha_lifecycle_archive_bounded(
        env,
        request_norito,
        label,
        request_max_bytes,
        KAGEMUSHA_JNI_LIFECYCLE_RESULT_MAX_BYTES_V4,
        invoke,
    )
}

#[cfg(all(
    feature = "kagemusha-candidate-evidence-lab",
    any(
        target_os = "android",
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    )
))]
fn java_native_kagemusha_candidate_lab_append_v4(
    env: &mut JNIEnv<'_>,
    request_norito: JByteArray<'_>,
    recipient_request_norito: JByteArray<'_>,
    verified_at_ms: jlong,
) -> jbyteArray {
    let _permit = match try_preacquire_kagemusha_heavy_proof_permit_v4() {
        Ok(permit) => permit,
        Err(error) => {
            let message =
                match java_kagemusha_lifecycle_status("candidate-lab V4 append", error.code()) {
                    JavaKagemushaLifecycleFailure::Invalid(message)
                    | JavaKagemushaLifecycleFailure::Unavailable(message) => message,
                };
            throw_java_illegal_state(env, message);
            return std::ptr::null_mut();
        }
    };
    let recipient = match read_java_byte_array_bounded(
        env,
        &recipient_request_norito,
        "recipientRequestNorito",
        KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V2,
    ) {
        Some(bytes) => bytes,
        None => {
            throw_java_illegal_argument(
                env,
                "candidate-lab recipient request is invalid".to_owned(),
            );
            return std::ptr::null_mut();
        }
    };
    let verified_at_ms = match u64::try_from(verified_at_ms)
        .ok()
        .filter(|value| *value != 0)
    {
        Some(value) => value,
        None => {
            throw_java_illegal_argument(env, "verifiedAtMilliseconds must be positive".to_owned());
            return std::ptr::null_mut();
        }
    };
    let recipient_len = match c_ulong::try_from(recipient.len()) {
        Ok(length) => length,
        Err(_) => {
            throw_java_illegal_argument(
                env,
                "candidate-lab recipient request exceeds native range".to_owned(),
            );
            return std::ptr::null_mut();
        }
    };
    java_native_kagemusha_lifecycle_archive_v4(
        env,
        request_norito,
        "candidate-lab V4 append",
        KAGEMUSHA_APPEND_LOCAL_MAX_V4,
        &mut |request_ptr, request_len, output, output_len| unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_append_v4(
                request_ptr,
                request_len,
                recipient.as_ptr(),
                recipient_len,
                verified_at_ms,
                output,
                output_len,
            )
        },
    )
}

fn java_kagemusha_arrays(
    env: &mut JNIEnv<'_>,
    fields: &[Vec<u8>],
) -> Result<jobjectArray, String> {
    let byte_array_class = env.find_class("[B").map_err(|error| error.to_string())?;
    let length = i32::try_from(fields.len()).map_err(|_| "too many Kagemusha result fields")?;
    let result = env
        .new_object_array(length, byte_array_class, JObject::null())
        .map_err(|error| error.to_string())?;
    for (index, field) in fields.iter().enumerate() {
        let value = env
            .byte_array_from_slice(field)
            .map_err(|error| error.to_string())?;
        env.set_object_array_element(&result, index as i32, value)
            .map_err(|error| error.to_string())?;
    }
    Ok(result.into_raw())
}

fn zeroize_java_kagemusha_result_fields(fields: &mut [Vec<u8>]) {
    for field in fields {
        field.zeroize();
    }
}

fn java_kagemusha_secret_byte_arrays(
    env: &mut JNIEnv<'_>,
    fields: &mut [Vec<u8>],
) -> Result<jobjectArray, String> {
    let result = java_kagemusha_arrays(env, fields);
    zeroize_java_kagemusha_result_fields(fields);
    result
}

fn java_kagemusha_change_preparation_fields_v4(
    env: &mut JNIEnv<'_>,
    opening: &KagemushaNoteOpeningV2,
    output: &KagemushaSpendableNoteDescriptorV2,
    encoding_context: &str,
) -> Result<jobjectArray, String> {
    let opening_archive = Zeroizing::new(
        norito::to_bytes(opening)
            .map_err(|error| format!("failed to encode {encoding_context} opening: {error}"))?,
    );
    let mut fields = vec![
        opening_archive.to_vec(),
        opening.rho.to_vec(),
        opening.diversifier.to_vec(),
        output.note_commitment.to_vec(),
        output.spend_nullifier.to_vec(),
        output.amount.atomic_units.to_string().into_bytes(),
        output.amount.scale.to_string().into_bytes(),
    ];
    java_kagemusha_secret_byte_arrays(env, &mut fields)
}

fn java_kagemusha_text(
    env: &mut JNIEnv<'_>,
    value: &JByteArray<'_>,
    field: &str,
) -> Result<String, String> {
    let bytes = read_java_byte_array(env, value, field)
        .ok_or_else(|| format!("{field} must be UTF-8 bytes"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{field} must be UTF-8"))?;
    if text.is_empty()
        || text.len() > 512
        || text.trim() != text
        || text.chars().any(char::is_control)
    {
        return Err(format!("{field} must be canonical non-empty text"));
    }
    Ok(text)
}

fn java_kagemusha_fixed32(
    env: &mut JNIEnv<'_>,
    value: &JByteArray<'_>,
    field: &str,
) -> Result<[u8; 32], String> {
    Ok(*java_kagemusha_fixed32_sensitive(env, value, field)?)
}

fn java_kagemusha_fixed32_sensitive(
    env: &mut JNIEnv<'_>,
    value: &JByteArray<'_>,
    field: &str,
) -> Result<Zeroizing<[u8; 32]>, String> {
    let bytes = Zeroizing::new(
        read_java_byte_array(env, value, field)
            .ok_or_else(|| format!("{field} must be a byte array"))?,
    );
    if bytes.len() != 32 {
        return Err(format!("{field} must contain exactly 32 bytes"));
    }
    let mut fixed = Zeroizing::new([0_u8; 32]);
    fixed.copy_from_slice(bytes.as_slice());
    if *fixed == [0; 32] {
        return Err(format!("{field} must be non-zero"));
    }
    Ok(fixed)
}

fn java_kagemusha_note_opening_v2(
    env: &mut JNIEnv<'_>,
    spend_key: &JByteArray<'_>,
    rho: &JByteArray<'_>,
    diversifier: &JByteArray<'_>,
) -> Result<KagemushaNoteOpeningV2, String> {
    let spend_key = java_kagemusha_fixed32_sensitive(env, spend_key, "spendKey")?;
    let rho = java_kagemusha_fixed32_sensitive(env, rho, "rho")?;
    let diversifier = java_kagemusha_fixed32_sensitive(env, diversifier, "diversifier")?;
    let opening = KagemushaNoteOpeningV2 {
        spend_key: *spend_key,
        rho: *rho,
        diversifier: *diversifier,
    };
    opening
        .validate()
        .map_err(|_| "note opening is invalid".to_owned())?;
    Ok(opening)
}

fn java_kagemusha_amount(
    env: &mut JNIEnv<'_>,
    atomic_units: &JByteArray<'_>,
    scale: jint,
) -> Result<KagemushaScaledAmountV2, String> {
    let atomic_text = java_kagemusha_text(env, atomic_units, "atomicUnits")?;
    if atomic_text.len() > 39
        || !atomic_text.bytes().all(|byte| byte.is_ascii_digit())
        || atomic_text.starts_with('0')
    {
        return Err("atomicUnits must be a canonical positive u128 decimal".to_owned());
    }
    let atomic = atomic_text
        .parse::<u128>()
        .map_err(|_| "atomicUnits must fit in u128".to_owned())?;
    let scale = u32::try_from(scale).map_err(|_| "scale must be non-negative".to_owned())?;
    KagemushaScaledAmountV2::new(atomic, scale)
        .map_err(|_| "amount or scale is outside the Kagemusha domain".to_owned())
}

fn java_kagemusha_result<T>(
    env: &mut JNIEnv<'_>,
    label: &str,
    body: impl FnOnce(&mut JNIEnv<'_>) -> Result<T, String>,
) -> T
where
    T: Default,
{
    match body(env) {
        Ok(value) => value,
        Err(message) => {
            throw_java_illegal_argument(env, format!("Kagemusha {label}: {message}"));
            T::default()
        }
    }
}

#[cfg(any(
    test,
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
fn kagemusha_branch_claims_conflict_v2(
    left: &KagemushaRecursiveSpendBranchClaimV2,
    right: &KagemushaRecursiveSpendBranchClaimV2,
) -> Result<bool, String> {
    left.validate()
        .map_err(|_| "left branch claim is invalid".to_owned())?;
    right
        .validate()
        .map_err(|_| "right branch claim is invalid".to_owned())?;
    left.conflicts_with(right)
        .map_err(|_| "branch claims could not be compared".to_owned())
}

fn java_kagemusha_decode_archive<T>(
    env: &mut JNIEnv<'_>,
    archive: &JByteArray<'_>,
    field: &str,
) -> Result<T, String>
where
    T: KagemushaCanonicalDecodeSchema + NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let bytes = read_java_byte_array_bounded(
        env,
        archive,
        field,
        KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4,
    )
    .ok_or_else(|| {
        format!(
            "{field} must contain 1..{KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4} bytes"
        )
    })?;
    decode_canonical_kagemusha_archive(&bytes)
        .map_err(|_| format!("{field} is not a canonical typed archive"))
}

fn java_kagemusha_decode_sensitive_archive<T>(
    env: &mut JNIEnv<'_>,
    archive: &JByteArray<'_>,
    field: &str,
) -> Result<T, String>
where
    T: KagemushaCanonicalDecodeSchema + KagemushaSensitiveArchive + NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let bytes = Zeroizing::new(
        read_java_byte_array_bounded(
            env,
            archive,
            field,
            KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4,
        )
        .ok_or_else(|| {
            format!(
                "{field} must contain 1..{KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4} bytes"
            )
        })?,
    );
    decode_canonical_kagemusha_sensitive_archive(bytes.as_slice())
        .map_err(|_| format!("{field} is not a canonical typed archive"))
}

fn java_kagemusha_decode_archive_bounded<T>(
    env: &mut JNIEnv<'_>,
    archive: &JByteArray<'_>,
    field: &str,
    maximum: usize,
) -> Result<T, String>
where
    T: KagemushaCanonicalDecodeSchema + NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let bytes = read_java_byte_array_bounded(env, archive, field, maximum)
        .ok_or_else(|| format!("{field} must contain 1..{maximum} bytes"))?;
    decode_canonical_kagemusha_archive(&bytes)
        .map_err(|_| format!("{field} is not a canonical typed archive"))
}

type JavaKagemushaAcknowledgementContextV2 = (
    KagemushaRecipientPaymentRequestV2,
    KagemushaRecursiveSpendPeerPaymentV4,
);

fn java_kagemusha_acknowledgement_context_v2(
    env: &mut JNIEnv<'_>,
    request: &JByteArray<'_>,
    payment: &JByteArray<'_>,
) -> Result<JavaKagemushaAcknowledgementContextV2, String> {
    Ok((
        java_kagemusha_decode_archive_bounded(
            env,
            request,
            "recipientRequest",
            KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V2,
        )?,
        java_kagemusha_decode_archive_bounded(
            env,
            payment,
            "peerPayment",
            KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V4,
        )?,
    ))
}

struct JavaKagemushaSensitiveOpeningV2 {
    value: KagemushaNoteOpeningV2,
}

impl Drop for JavaKagemushaSensitiveOpeningV2 {
    fn drop(&mut self) {
        self.value.zeroize();
    }
}

struct JavaKagemushaSensitiveMembershipWitnessV2 {
    value: KagemushaNoteMembershipWitnessV2,
}

impl Drop for JavaKagemushaSensitiveMembershipWitnessV2 {
    fn drop(&mut self) {
        zeroize_kagemusha_note_membership_witness_v2(&mut self.value);
    }
}

fn java_kagemusha_optional_opening(
    env: &mut JNIEnv<'_>,
    archive: &JByteArray<'_>,
    field: &str,
) -> Result<Option<JavaKagemushaSensitiveOpeningV2>, String> {
    let bytes = Zeroizing::new(
        read_java_byte_array(env, archive, field)
            .ok_or_else(|| format!("{field} must be bytes"))?,
    );
    if bytes.is_empty() {
        return Ok(None);
    }
    let opening = decode_canonical_kagemusha_sensitive_archive::<KagemushaNoteOpeningV2>(&bytes)
        .map_err(|_| format!("{field} is not a canonical note opening"))?;
    opening
        .validate()
        .map_err(|_| format!("{field} is invalid"))?;
    Ok(Some(JavaKagemushaSensitiveOpeningV2 { value: opening }))
}

const KAGEMUSHA_JVM_EXACT_STATE_PROJECTION_VERSION_V1: u32 = 1;

fn java_kagemusha_projection_version_v1() -> Vec<u8> {
    KAGEMUSHA_JVM_EXACT_STATE_PROJECTION_VERSION_V1
        .to_be_bytes()
        .to_vec()
}

fn java_kagemusha_count_v1(value: usize, field: &str) -> Result<Vec<u8>, String> {
    if !(1..=offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_BRANCH_CLAIMS_V2)
        .contains(&value)
    {
        return Err(format!("{field} count is outside the exact-state limit"));
    }
    u32::try_from(value)
        .map(u32::to_be_bytes)
        .map(|bytes| bytes.to_vec())
        .map_err(|_| format!("{field} count exceeds the projection range"))
}

fn java_kagemusha_validate_claims_v1(
    claims: &[KagemushaRecursiveSpendBranchClaimV2],
) -> Result<(), String> {
    java_kagemusha_count_v1(claims.len(), "branchClaims")?;
    for claim in claims {
        claim
            .validate()
            .map_err(|_| "branch claim is invalid".to_owned())?;
    }
    if claims.windows(2).any(|pair| pair[0].path >= pair[1].path)
        || claims.iter().enumerate().any(|(index, left)| {
            claims[index + 1..]
                .iter()
                .any(|right| left.path.conflicts_with(right.path))
        })
    {
        return Err("branch claims are not canonical independent exact-state paths".to_owned());
    }
    Ok(())
}

#[doc = "Append the canonical exact-state projection of one independently spendable branch.\n\nThe tuple is deliberately self-authenticating: the bundle is validated first and is the\nsole source of every projected public field. Claims are emitted individually in their\nalready-canonical statement order, preceded by a fixed-width count. No retired parent-claim\nor claim-digest convenience value is synthesized."]
fn java_kagemusha_append_branch_projection_v1(
    fields: &mut Vec<Vec<u8>>,
    bundle: &KagemushaRecursiveSpendBundleV4,
    witness: &KagemushaNoteMembershipWitnessV2,
) -> Result<(), String> {
    bundle
        .validate_public_binding()
        .map_err(|_| "branch bundle binding is invalid".to_owned())?;
    java_kagemusha_validate_claims_v1(&bundle.statement.branch_claims)?;
    validate_kagemusha_note_membership_witness_v2(witness)
        .map_err(|_| "branch membership witness is invalid".to_owned())?;
    if witness.input_path.root != bundle.statement.final_root
        || witness.dummy_input_path.root != bundle.statement.final_root
    {
        return Err("branch membership witness does not bind the bundle root".to_owned());
    }
    let note = &bundle.statement.current_note;
    let bundle_archive = norito::to_bytes(bundle)
        .map_err(|error| format!("failed to encode branch bundle: {error}"))?;
    let witness_archive = norito::to_bytes(witness)
        .map_err(|error| format!("failed to encode branch witness: {error}"))?;
    let artifact_binding = norito::to_bytes(&bundle.statement.artifact_binding)
        .map_err(|error| format!("failed to encode branch artifact binding: {error}"))?;
    let bundle_digest = bundle
        .digest()
        .map_err(|_| "branch bundle digest is invalid".to_owned())?;
    fields.extend([
        bundle_archive,
        witness_archive,
        note.note_commitment.to_vec(),
        note.spend_nullifier.to_vec(),
        note.amount.atomic_units.to_string().into_bytes(),
        note.amount.scale.to_string().into_bytes(),
        bundle.statement.peer_hop_count.to_string().into_bytes(),
        bundle.statement.proof_step_count.to_string().into_bytes(),
        bundle_digest.to_vec(),
        artifact_binding,
        java_kagemusha_count_v1(bundle.statement.branch_claims.len(), "branchClaims")?,
    ]);
    for claim in &bundle.statement.branch_claims {
        fields.push(
            norito::to_bytes(claim)
                .map_err(|error| format!("failed to encode branch claim: {error}"))?,
        );
    }
    Ok(())
}

fn java_kagemusha_byte_array_vector(
    env: &mut JNIEnv<'_>,
    values: &JObjectArray<'_>,
    field: &str,
) -> Result<Vec<Zeroizing<Vec<u8>>>, String> {
    let count = env
        .get_array_length(values)
        .map_err(|error| format!("failed to read {field} count: {error}"))?;
    let mut result = Vec::with_capacity(usize::try_from(count).unwrap_or_default());
    for index in 0..count {
        let object = env
            .get_object_array_element(values, index)
            .map_err(|error| format!("failed to read {field}[{index}]: {error}"))?;
        if object.is_null() {
            return Err(format!("{field}[{index}] must be a byte array"));
        }
        let array = JByteArray::from(object);
        let bytes = read_java_byte_array(env, &array, &format!("{field}[{index}]"))
            .ok_or_else(|| format!("{field}[{index}] must be a byte array"))?;
        result.push(Zeroizing::new(bytes));
    }
    Ok(result)
}

fn java_kagemusha_bounded_arrays(
    env: &mut JNIEnv<'_>,
    values: &JObjectArray<'_>,
    field: &str,
    maximum_count: usize,
    maximum_bytes: usize,
) -> Result<Vec<Zeroizing<Vec<u8>>>, String> {
    let count = env
        .get_array_length(values)
        .map_err(|error| format!("failed to read {field} count: {error}"))?;
    let count = usize::try_from(count).map_err(|_| format!("{field} count is invalid"))?;
    if count > maximum_count {
        return Err(format!(
            "{field} must contain at most {maximum_count} entries"
        ));
    }
    let mut result = Vec::with_capacity(count);
    for index in 0..count {
        let object = env
            .get_object_array_element(
                values,
                i32::try_from(index).map_err(|_| format!("{field} count is invalid"))?,
            )
            .map_err(|error| format!("failed to read {field}[{index}]: {error}"))?;
        if object.is_null() {
            return Err(format!("{field}[{index}] must be a byte array"));
        }
        let array = JByteArray::from(object);
        let bytes =
            read_java_byte_array_bounded(env, &array, &format!("{field}[{index}]"), maximum_bytes)
                .ok_or_else(|| format!("{field}[{index}] must contain 1..{maximum_bytes} bytes"))?;
        result.push(Zeroizing::new(bytes));
    }
    Ok(result)
}

fn java_kagemusha_decimal_u32(bytes: &[u8], field: &str) -> Result<u32, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{field} must be UTF-8"))?;
    if text.is_empty()
        || !text.bytes().all(|byte| byte.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return Err(format!("{field} must be a canonical unsigned decimal"));
    }
    text.parse::<u32>()
        .map_err(|_| format!("{field} must fit in u32"))
}

fn java_kagemusha_output_path_v4(
    leaf_index: u32,
    flattened_siblings: &[u8],
    directions: &[u8],
    root_bytes: &[u8],
    field: &str,
) -> Result<KagemushaConfidentialMerklePathV2, String> {
    let tree_depth = offline::KAGEMUSHA_CONFIDENTIAL_TREE_DEPTH_V2;
    if flattened_siblings.len() != tree_depth * 32 {
        return Err(format!(
            "{field}.siblings must contain exactly {tree_depth} 32-byte nodes"
        ));
    }
    let root: [u8; 32] = root_bytes
        .try_into()
        .map_err(|_| format!("{field}.root must contain exactly 32 bytes"))?;
    if root == [0; 32] {
        return Err(format!("{field}.root must be non-zero"));
    }
    let path = KagemushaConfidentialMerklePathV2 {
        siblings: flattened_siblings
            .chunks_exact(32)
            .map(|chunk| <[u8; 32]>::try_from(chunk).expect("32-byte chunk"))
            .collect(),
        directions: directions.to_vec(),
        root,
    };
    path.validate_for_leaf_index(leaf_index)
        .map_err(|_| format!("{field} shape, directions, or leaf index is invalid"))?;
    Ok(path)
}

fn java_kagemusha_output_leaf_fields_v4(
    fields: &[Zeroizing<Vec<u8>>],
    field: &str,
) -> Result<Option<KagemushaOutputMembershipLeafPathsV4>, String> {
    if fields.is_empty() {
        return Ok(None);
    }
    if fields.len() != 7 {
        return Err(format!("{field} must contain exactly seven fields"));
    }
    let leaf_index = java_kagemusha_decimal_u32(&fields[0], &format!("{field}.leafIndex"))?;
    Ok(Some(KagemushaOutputMembershipLeafPathsV4 {
        leaf_index,
        update_path: java_kagemusha_output_path_v4(
            leaf_index,
            &fields[1],
            &fields[2],
            &fields[3],
            &format!("{field}.updatePath"),
        )?,
        membership_path: java_kagemusha_output_path_v4(
            leaf_index,
            &fields[4],
            &fields[5],
            &fields[6],
            &format!("{field}.membershipPath"),
        )?,
    }))
}

fn java_kagemusha_copy_c_archive_v4(
    status: c_int,
    output: *mut c_uchar,
    output_len: c_ulong,
    maximum: usize,
    label: &str,
) -> Result<Vec<u8>, String> {
    if status != 0 {
        if !output.is_null() {
            connect_norito_free(output);
        }
        return Err(format!("{label} was rejected with native status {status}"));
    }
    let length = match usize::try_from(output_len) {
        Ok(length) => length,
        Err(_) => {
            if !output.is_null() {
                connect_norito_free(output);
            }
            return Err(format!("{label} result length exceeds the JVM range"));
        }
    };
    if output.is_null() || kagemusha_archive_out_of_bounds_for(length, maximum) {
        if !output.is_null() {
            connect_norito_free(output);
        }
        return Err(format!("{label} returned an invalid result archive"));
    }
    let archive = unsafe { std::slice::from_raw_parts(output, length) }.to_vec();
    connect_norito_free(output);
    Ok(archive)
}

fn java_kagemusha_output_path_projection_fields_v4(
    leaf_index: u32,
    path: &KagemushaConfidentialMerklePathV2,
) -> Vec<Vec<u8>> {
    vec![
        leaf_index.to_string().into_bytes(),
        path.siblings.iter().flatten().copied().collect(),
        path.directions.clone(),
        path.root.to_vec(),
    ]
}

fn java_kagemusha_output_leaf_projection_fields_v4(
    leaf: Option<&KagemushaOutputMembershipLeafPathsV4>,
) -> Vec<Vec<u8>> {
    let Some(leaf) = leaf else {
        return vec![Vec::new(); 7];
    };
    let mut fields =
        java_kagemusha_output_path_projection_fields_v4(leaf.leaf_index, &leaf.update_path);
    let membership =
        java_kagemusha_output_path_projection_fields_v4(leaf.leaf_index, &leaf.membership_path);
    fields.extend(membership.into_iter().skip(1));
    fields
}

#[cfg(all(
    feature = "kagemusha-candidate-evidence-lab",
    any(
        target_os = "android",
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    )
))]
fn java_native_kagemusha_candidate_lab_validate_branch_v4(
    env: &mut JNIEnv<'_>,
    bundle: JByteArray<'_>,
    provenance: JByteArray<'_>,
    membership_witness: JByteArray<'_>,
    opening: JByteArray<'_>,
    block_height: jlong,
) -> jbyteArray {
    let _permit = match try_preacquire_kagemusha_heavy_proof_permit_v4() {
        Ok(permit) => permit,
        Err(_) => {
            throw_java_illegal_state(
                env,
                "Candidate-lab Kagemusha V4 branch validation is busy; retry after the active proof completes"
                    .to_owned(),
            );
            return std::ptr::null_mut();
        }
    };
    java_kagemusha_result(env, "candidate-lab V4 branch validation", |env| {
        let bundle = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendBundleV4>(
            env,
            &bundle,
            "bundle",
            KAGEMUSHA_PEER_MAX_V4,
        )?;
        let provenance = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendTopUpProvenanceV4>(
            env,
            &provenance,
            "topUpProvenance",
            KAGEMUSHA_PROVENANCE_MAX_V4,
        )?;
        let witness = JavaKagemushaSensitiveMembershipWitnessV2 {
            value: java_kagemusha_decode_sensitive_archive::<KagemushaNoteMembershipWitnessV2>(
                env,
                &membership_witness,
                "membershipWitness",
            )?,
        };
        let opening = JavaKagemushaSensitiveOpeningV2 {
            value: java_kagemusha_decode_sensitive_archive::<KagemushaNoteOpeningV2>(
                env, &opening, "opening",
            )?,
        };
        let block_height = java_positive_u64(block_height, "blockHeight must be positive")?;
        let outcome = (|| {
            let installed = require_kagemusha_candidate_evidence_lab_artifact_binding_v4(
                &bundle.statement.artifact_binding,
            )
            .map_err(|_| "candidate-lab artifact binding is unavailable".to_owned())?;
            let frontier = validate_kagemusha_recursive_spend_branch_against_installed_v4(
                &bundle,
                &provenance,
                &witness.value,
                &opening.value,
                block_height,
                installed.as_ref(),
            )
            .map_err(|_| "candidate-lab branch proof or opening is invalid".to_owned())?;
            norito::to_bytes(&frontier)
                .map_err(|error| format!("failed to encode candidate-lab frontier: {error}"))
        })();
        let archive = outcome?;
        java_byte_array_raw(env, &archive)
    })
}

fn kagemusha_append_inputs_conflict_v4(
    left: &KagemushaRecursiveSpendBundleV4,
    right: &KagemushaRecursiveSpendBundleV4,
) -> bool {
    let left_note = &left.statement.current_note;
    let right_note = &right.statement.current_note;
    left_note.note_commitment == right_note.note_commitment
        || left_note.note_commitment == right_note.spend_nullifier
        || left_note.spend_nullifier == right_note.note_commitment
        || left_note.spend_nullifier == right_note.spend_nullifier
        || left.statement.branch_claims.iter().any(|left_claim| {
            right
                .statement
                .branch_claims
                .iter()
                .any(|right_claim| left_claim.path.conflicts_with(right_claim.path))
        })
}

struct JavaKagemushaAppendInputV4 {
    canonical_sha256: [u8; 32],
    bundle: KagemushaRecursiveSpendBundleV4,
    topup_provenance: KagemushaRecursiveSpendTopUpProvenanceV4,
    opening: KagemushaNoteOpeningV2,
    witness: KagemushaNoteMembershipWitnessV2,
}

impl Drop for JavaKagemushaAppendInputV4 {
    fn drop(&mut self) {
        self.opening.zeroize();
        zeroize_kagemusha_note_membership_witness_v2(&mut self.witness);
    }
}

fn java_native_kagemusha_project_init_result_v4(
    env: &mut JNIEnv<'_>,
    result: JByteArray<'_>,
) -> jobjectArray {
    java_kagemusha_result(env, "V4 init result projection", |env| {
        let result = java_kagemusha_decode_archive::<KagemushaRecursiveSpendInitResultV4>(env, &result, "initResult")?;
        result
            .bundle
            .validate_public_binding()
            .map_err(|_| "V4 init result binding is invalid".to_owned())?;
        result
            .membership_witness
            .validate_for_statement_v4(&result.bundle.statement)
            .map_err(|_| "V4 init membership witness is invalid".to_owned())?;
        result
            .topup_provenance
            .validate_for_bundle(&result.bundle)
            .map_err(|_| "V4 init top-up provenance is invalid".to_owned())?;
        let statement_digest = result
            .bundle
            .statement
            .digest()
            .map_err(|_| "V4 init statement digest is invalid".to_owned())?;
        if result.public_statement_digest == [0; 32]
            || result.public_statement_digest != statement_digest
            || result.public_statement_digest
                != result.bundle.recursive_proof.public_statement_digest
        {
            return Err("V4 init public statement digest is invalid".to_owned());
        }
        let provenance = norito::to_bytes(&result.topup_provenance)
            .map_err(|error| format!("failed to encode V4 init top-up provenance: {error}"))?;
        let mut fields = vec![java_kagemusha_projection_version_v1(), provenance];
        java_kagemusha_append_branch_projection_v1(
            &mut fields,
            &result.bundle,
            &result.membership_witness,
        )?;
        fields.push(result.public_statement_digest.to_vec());
        java_kagemusha_arrays(env, &fields)
    })
}

fn java_native_kagemusha_project_split_result_v4(
    env: &mut JNIEnv<'_>,
    split: JByteArray<'_>,
) -> jobjectArray {
    java_kagemusha_result(env, "split result projection", |env| {
        let split = java_kagemusha_decode_archive::<KagemushaRecursiveSpendSplitResultV4>(env, &split, "splitResult")?;
        split
            .validate_public_binding()
            .map_err(|_| "split result binding is invalid".to_owned())?;
        let payment =
            KagemushaRecursiveSpendPeerPaymentV4::from_split_result(
                &split,
            )
            .map_err(|_| "recipient peer-payment projection failed".to_owned())?;
        let payment_archive = norito::to_bytes(&payment)
            .map_err(|error| format!("failed to encode recipient peer payment: {error}"))?;
        if payment_archive.len() > KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V4 {
            return Err("recipient peer payment exceeds the V4 peer archive limit".to_owned());
        }
        let mut fields = vec![
            java_kagemusha_projection_version_v1(),
            payment_archive,
            split.split.operation_id.to_vec(),
            split.split.recipient_request_digest.to_vec(),
            split.split_binding_digest.to_vec(),
            norito::to_bytes(&split.recipient_topup_provenance).map_err(|error| {
                format!("failed to encode recipient top-up provenance: {error}")
            })?,
        ];
        java_kagemusha_append_branch_projection_v1(
            &mut fields,
            &split.recipient_bundle,
            &split.recipient_membership_witness,
        )?;
        let change_present = validate_kagemusha_optional_branch_presence_v2(
            split.change_bundle.is_some(),
            split.change_membership_witness.is_some(),
        )
        .map_err(|_| "split result has incomplete change material".to_owned())?;
        fields.push(vec![u8::from(change_present)]);
        if let (Some(bundle), Some(witness)) =
            (&split.change_bundle, &split.change_membership_witness)
        {
            fields.push(
                norito::to_bytes(
                    split
                        .change_topup_provenance
                        .as_ref()
                        .ok_or_else(|| "split result is missing change provenance".to_owned())?,
                )
                .map_err(|error| format!("failed to encode change top-up provenance: {error}"))?,
            );
            java_kagemusha_append_branch_projection_v1(&mut fields, bundle, witness)?;
        }
        java_kagemusha_arrays(env, &fields)
    })
}

fn java_native_kagemusha_project_verify_result_v4(
    env: &mut JNIEnv<'_>,
    result: JByteArray<'_>,
) -> jobjectArray {
    java_kagemusha_result(env, "verify result projection", |env| {
        let result = java_kagemusha_decode_archive::<KagemushaRecursiveSpendVerifyResultV4>(env, &result, "verifyResult")?;
        result
            .validate_public_binding()
            .map_err(|_| "verify result binding is invalid".to_owned())?;
        let summary = &result.summary;
        summary
            .amount
            .validate()
            .map_err(|_| "verified amount is invalid".to_owned())?;
        summary
            .artifact_binding
            .validate()
            .map_err(|_| "verified artifact binding is invalid".to_owned())?;
        java_kagemusha_validate_claims_v1(&summary.branch_claims)?;
        if summary.note_commitment == [0; 32]
            || summary.spend_nullifier == [0; 32]
            || summary.note_commitment == summary.spend_nullifier
            || summary.bundle_digest == [0; 32]
            || summary.hop_count
                > offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2
            || summary.proof_step_count == 0
            || summary.proof_step_count
                > offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PROOF_STEPS_V2
        {
            return Err("verified exact-state summary is invalid".to_owned());
        }
        let artifact_binding = norito::to_bytes(&summary.artifact_binding)
            .map_err(|error| format!("failed to encode verified artifact binding: {error}"))?;
        let mut fields = vec![
            java_kagemusha_projection_version_v1(),
            vec![u8::from(result.valid)],
            vec![u8::from(result.chain_admissible)],
            vec![u8::from(result.lineage_redeemable)],
            vec![u8::from(result.witnessless_redemption_supported)],
            summary.note_commitment.to_vec(),
            summary.spend_nullifier.to_vec(),
            summary.amount.atomic_units.to_string().into_bytes(),
            summary.amount.scale.to_string().into_bytes(),
            summary.hop_count.to_string().into_bytes(),
            summary.proof_step_count.to_string().into_bytes(),
            summary.bundle_digest.to_vec(),
            summary.asset.to_string().into_bytes(),
            artifact_binding,
            result.recipient_request_digest.to_vec(),
            result.request_output_binding_digest.to_vec(),
            result.verifier_key_id.backend.as_bytes().to_vec(),
            result.verifier_key_id.name.as_bytes().to_vec(),
            result.verifier_circuit_id.as_bytes().to_vec(),
            result
                .verifier_activation_height
                .map_or_else(Vec::new, |height| height.to_string().into_bytes()),
            result
                .verifier_withdraw_height
                .map_or_else(Vec::new, |height| height.to_string().into_bytes()),
            result.verified_at_block_height.to_string().into_bytes(),
            result.verified_at_ms.to_string().into_bytes(),
            java_kagemusha_count_v1(summary.branch_claims.len(), "branchClaims")?,
        ];
        for claim in &summary.branch_claims {
            fields.push(
                norito::to_bytes(claim)
                    .map_err(|error| format!("failed to encode verified branch claim: {error}"))?,
            );
        }
        java_kagemusha_arrays(env, &fields)
    })
}

#[cfg(all(
    feature = "kagemusha-candidate-evidence-lab",
    any(
        target_os = "android",
        target_os = "linux",
        target_os = "macos",
        target_os = "windows"
    )
))]
fn java_native_kagemusha_candidate_lab_project_redeem_result_v4(
    env: &mut JNIEnv<'_>,
    result: JByteArray<'_>,
) -> jobjectArray {
    java_kagemusha_result(env, "candidate-lab redeem projection", |env| {
        let result = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendRedeemBuildResultV4>(
            env,
            &result,
            "redeemBuildResult",
            KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4,
        )?;
        result
            .validate_public_binding()
            .map_err(|_| "candidate-lab redeem result binding is invalid".to_owned())?;
        let unsigned = norito::to_bytes(&result.unsigned)
            .map_err(|error| format!("failed to encode unsigned redemption: {error}"))?;
        let redeemed_atomic_units = result.unsigned.amount.atomic_units.to_string().into_bytes();
        let redeemed_scale = result.unsigned.amount.scale.to_string().into_bytes();
        let mut fields = vec![
            java_kagemusha_projection_version_v1(),
            unsigned,
            result.authorization_digest.to_vec(),
            result.operation_id.to_vec(),
        ];
        let change_present = validate_kagemusha_optional_branch_presence_v2(
            result.offline_change_bundle.is_some(),
            result.offline_change_membership_witness.is_some(),
        )
        .map_err(|_| "candidate-lab redeem result has incomplete change material".to_owned())?;
        fields.push(vec![u8::from(change_present)]);
        if let (Some(bundle), Some(witness)) = (
            &result.offline_change_bundle,
            &result.offline_change_membership_witness,
        ) {
            fields.push(
                norito::to_bytes(result.offline_change_topup_provenance.as_ref().ok_or_else(
                    || "candidate-lab redeem result is missing change provenance".to_owned(),
                )?)
                .map_err(|error| {
                    format!("failed to encode redemption change top-up provenance: {error}")
                })?,
            );
            java_kagemusha_append_branch_projection_v1(&mut fields, bundle, witness)?;
        }
        // Explicitly append the native-validated public redemption amount so
        // the evidence app can prove redeemed + change == verified input.
        fields.push(redeemed_atomic_units);
        fields.push(redeemed_scale);
        java_kagemusha_arrays(env, &fields)
    })
}

fn java_native_kagemusha_build_init_request_v4(
    env: &mut JNIEnv<'_>,
    anchor: JByteArray<'_>,
    finality_proof: JByteArray<'_>,
    roster_artifact: JByteArray<'_>,
    opening: JByteArray<'_>,
    output_membership: JByteArray<'_>,
) -> jbyteArray {
    java_kagemusha_result(env, "V4 init request construction", |env| {
        let anchor = java_kagemusha_decode_archive::<KagemushaRecursiveSpendTopUpAnchorV4>(env, &anchor, "topUpAnchor")?;
        let finality_proof = java_kagemusha_decode_archive::<KagemushaTopUpFinalityProofV2>(env, &finality_proof, "topUpFinalityProof")?;
        let roster_artifact = java_kagemusha_decode_archive::<KagemushaTopUpFinalityRosterArtifactV2>(env, &roster_artifact, "topUpFinalityRosterArtifact")?;
        let opening = java_kagemusha_decode_sensitive_archive::<KagemushaNoteOpeningV2>(
            env, &opening, "opening",
        )?;
        let output_membership = java_kagemusha_decode_sensitive_archive::<KagemushaOutputMembershipPathsV4>(env, &output_membership, "outputMembership")?;
        let request = KagemushaRecursiveSpendInitRequestV4 {
            artifact_binding: anchor.artifact_binding.clone(),
            topup_anchor: anchor,
            topup_finality_proof: finality_proof,
            topup_finality_roster_artifact: roster_artifact,
        };
        let mut local = KagemushaRecursiveSpendInitLocalRequestV4 {
            version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
            request,
            opening,
            output_membership,
        };
        local
            .validate_shape()
            .map_err(|_| "V4 init request fields are invalid".to_owned())?;
        let archive_result = norito::to_bytes(&local)
            .map_err(|error| format!("failed to encode V4 init request: {error}"));
        local.zeroize();
        let archive = Zeroizing::new(archive_result?);
        java_byte_array_raw(env, archive.as_slice())
    })
}

#[allow(clippy::too_many_arguments)]
fn java_native_kagemusha_build_append_request_with_policy_v4(
    env: &mut JNIEnv<'_>,
    bundles: JObjectArray<'_>,
    topup_provenances: JObjectArray<'_>,
    openings: JObjectArray<'_>,
    membership_witnesses: JObjectArray<'_>,
    change_opening: JByteArray<'_>,
    output_membership: JByteArray<'_>,
    verifier_commitment: JByteArray<'_>,
    operation_id: JByteArray<'_>,
    block_height: jlong,
    duplicate_single_input_for_negative_test: bool,
) -> jbyteArray {
    java_kagemusha_result(env, "V4 append request construction", |env| {
        let maximum_inputs = KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2;
        let bundle_archives = java_kagemusha_bounded_arrays(
            env,
            &bundles,
            "bundles",
            maximum_inputs,
            KAGEMUSHA_PEER_MAX_V4,
        )?;
        let provenance_archives = java_kagemusha_bounded_arrays(
            env,
            &topup_provenances,
            "topUpProvenances",
            maximum_inputs,
            KAGEMUSHA_PROVENANCE_MAX_V4,
        )?;
        let opening_archives = java_kagemusha_bounded_arrays(
            env,
            &openings,
            "openings",
            maximum_inputs,
            KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
        )?;
        let witness_archives = java_kagemusha_bounded_arrays(
            env,
            &membership_witnesses,
            "membershipWitnesses",
            maximum_inputs,
            KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
        )?;
        let input_count = bundle_archives.len();
        if input_count == 0
            || input_count > KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2
            || provenance_archives.len() != input_count
            || opening_archives.len() != input_count
            || witness_archives.len() != input_count
            || (duplicate_single_input_for_negative_test && input_count != 1)
        {
            return Err(
                "bundles, topUpProvenances, openings, and membershipWitnesses must have the same 1..2 count"
                    .to_owned(),
            );
        }
        let mut keyed_inputs = Vec::with_capacity(input_count);
        for index in 0..input_count {
            let bundle = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendBundleV4>(&bundle_archives[index])
            .map_err(|_| format!("bundles[{index}] is not a canonical V4 archive"))?;
            validate_kagemusha_bundle_shape_v4(&bundle)
                .map_err(|_| format!("bundles[{index}] V4 binding is invalid"))?;
            if provenance_archives[index].is_empty()
                || provenance_archives[index].len()
                    > KAGEMUSHA_PROVENANCE_MAX_V4
            {
                return Err(format!(
                    "topUpProvenances[{index}] exceeds the V4 provenance limit"
                ));
            }
            let topup_provenance = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendTopUpProvenanceV4>(&provenance_archives[index])
            .map_err(|_| format!("topUpProvenances[{index}] is not a canonical V4 archive"))?;
            topup_provenance
                .validate_for_bundle(&bundle)
                .map_err(|_| format!("topUpProvenances[{index}] binding is invalid"))?;
            let opening = decode_canonical_kagemusha_sensitive_archive::<KagemushaNoteOpeningV2>(
                &opening_archives[index],
            )
            .map_err(|_| format!("openings[{index}] is not a canonical typed archive"))?;
            opening
                .validate()
                .map_err(|_| format!("openings[{index}] is invalid"))?;
            let witness = JavaKagemushaSensitiveMembershipWitnessV2 {
                value: decode_canonical_kagemusha_sensitive_archive::<KagemushaNoteMembershipWitnessV2>(&witness_archives[index])
                .map_err(|_| {
                    format!("membershipWitnesses[{index}] is not a canonical typed archive")
                })?,
            };
            validate_kagemusha_note_membership_witness_v2(&witness.value)
                .map_err(|_| format!("membershipWitnesses[{index}] is invalid"))?;
            keyed_inputs.push(JavaKagemushaAppendInputV4 {
                canonical_sha256: Sha256::digest(&bundle_archives[index]).into(),
                bundle,
                topup_provenance,
                opening,
                witness: witness.value.clone(),
            });
        }
        keyed_inputs.sort_unstable_by_key(|input| input.canonical_sha256);
        if keyed_inputs
            .windows(2)
            .any(|pair| pair[0].canonical_sha256 == pair[1].canonical_sha256)
        {
            return Err("V4 append inputs contain a duplicate bundle".to_owned());
        }
        if keyed_inputs.len() == 2
            && kagemusha_append_inputs_conflict_v4(&keyed_inputs[0].bundle, &keyed_inputs[1].bundle)
        {
            return Err("V4 append inputs contain conflicting exact-state branches".to_owned());
        }
        let first_statement = &keyed_inputs[0].bundle.statement;
        if keyed_inputs.iter().any(|input| {
            input.bundle.statement.chain_id != first_statement.chain_id
                || input.bundle.statement.asset != first_statement.asset
                || input.bundle.statement.asset_scale != first_statement.asset_scale
                || input.bundle.statement.final_root != first_statement.final_root
                || input.bundle.statement.artifact_binding != first_statement.artifact_binding
                || input.witness.input_path.root != input.bundle.statement.final_root
                || input.witness.dummy_input_path.root != input.bundle.statement.final_root
        }) {
            return Err("V4 append inputs do not share one authenticated state context".to_owned());
        }
        let change_opening =
            java_kagemusha_optional_opening(env, &change_opening, "changeOpening")?;
        let output_membership = java_kagemusha_decode_sensitive_archive::<KagemushaOutputMembershipPathsV4>(env, &output_membership, "outputMembership")?;
        let verifier_commitment =
            java_kagemusha_fixed32(env, &verifier_commitment, "verifierCommitment")?;
        let operation_id = java_kagemusha_fixed32(env, &operation_id, "operationId")?;
        let block_height = java_positive_u64(block_height, "blockHeight must be positive")?;
        let mut local = KagemushaRecursiveSpendAppendLocalRequestV4 {
            version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
            previous_inputs: keyed_inputs
                .iter()
                .map(
                    |input| offline::KagemushaRecursiveSpendAppendInputV4 {
                        previous_bundle: input.bundle.clone(),
                        topup_provenance: input.topup_provenance.clone(),
                    },
                )
                .collect(),
            input_openings: keyed_inputs
                .iter()
                .map(|input| input.opening.clone())
                .collect(),
            input_membership_witnesses: keyed_inputs
                .iter()
                .map(|input| input.witness.clone())
                .collect(),
            change_opening: change_opening.as_ref().map(|opening| opening.value.clone()),
            output_artifact_binding: first_statement.artifact_binding.clone(),
            transfer_verifier_id: VerifyingKeyId::new(
                iroha_core::zk::ZK_BACKEND_HALO2_IPA,
                offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2,
            ),
            transfer_verifier_commitment: verifier_commitment,
            operation_id,
            block_height,
            output_membership,
        };
        local
            .validate_shape()
            .map_err(|_| "V4 append request fields are invalid".to_owned())?;
        if duplicate_single_input_for_negative_test {
            // Validate one exact spendable input first, then duplicate only its
            // already-bound branch material. The candidate-lab native append
            // boundary must be the component that observes and rejects reuse.
            local.previous_inputs.push(local.previous_inputs[0].clone());
            local.input_openings.push(local.input_openings[0].clone());
            local
                .input_membership_witnesses
                .push(local.input_membership_witnesses[0].clone());
        }
        let archive_result = norito::to_bytes(&local)
            .map_err(|error| format!("failed to encode V4 append request: {error}"));
        local.zeroize();
        let archive = Zeroizing::new(archive_result?);
        java_byte_array_raw(env, archive.as_slice())
    })
}

#[allow(clippy::too_many_arguments)]
fn java_native_kagemusha_build_append_request_v4(
    env: &mut JNIEnv<'_>,
    bundles: JObjectArray<'_>,
    topup_provenances: JObjectArray<'_>,
    openings: JObjectArray<'_>,
    membership_witnesses: JObjectArray<'_>,
    change_opening: JByteArray<'_>,
    output_membership: JByteArray<'_>,
    verifier_commitment: JByteArray<'_>,
    operation_id: JByteArray<'_>,
    block_height: jlong,
) -> jbyteArray {
    java_native_kagemusha_build_append_request_with_policy_v4(
        env,
        bundles,
        topup_provenances,
        openings,
        membership_witnesses,
        change_opening,
        output_membership,
        verifier_commitment,
        operation_id,
        block_height,
        false,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JavaKagemushaArtifactRegistryV4 {
    Production,
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    CandidateEvidenceLab,
}

fn validate_java_kagemusha_topup_provenance_v4(
    bundle: &KagemushaRecursiveSpendBundleV4,
    provenance: &KagemushaRecursiveSpendTopUpProvenanceV4,
    block_height: u64,
    registry: JavaKagemushaArtifactRegistryV4,
) -> BridgeResult<()> {
    match registry {
        JavaKagemushaArtifactRegistryV4::Production => {
            validate_kagemusha_topup_provenance_for_bundle_v4(bundle, provenance, block_height)
        }
        #[cfg(feature = "kagemusha-candidate-evidence-lab")]
        JavaKagemushaArtifactRegistryV4::CandidateEvidenceLab => {
            let installed = require_kagemusha_candidate_evidence_lab_artifact_binding_v4(
                &bundle.statement.artifact_binding,
            )?;
            validate_kagemusha_topup_provenance_for_bundle_against_installed_v4(
                bundle,
                provenance,
                block_height,
                installed.as_ref(),
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn java_native_kagemusha_build_verify_request_v4(
    env: &mut JNIEnv<'_>,
    bundle: JByteArray<'_>,
    recipient_request: JByteArray<'_>,
    topup_provenance: JByteArray<'_>,
    maximum_hops: jint,
    block_height: jlong,
    verified_at_ms: jlong,
    registry: JavaKagemushaArtifactRegistryV4,
) -> jbyteArray {
    java_kagemusha_result(env, "V4 verify request construction", |env| {
        let bundle = java_kagemusha_decode_archive::<KagemushaRecursiveSpendBundleV4>(env, &bundle, "bundle")?;
        validate_kagemusha_bundle_shape_v4(&bundle)
            .map_err(|_| "bundle V4 binding is invalid".to_owned())?;
        let recipient_request = java_kagemusha_decode_archive_bounded::<KagemushaRecipientPaymentRequestV2>(
            env,
            &recipient_request,
            "recipientRequest",
            KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V2,
        )?;
        let topup_provenance = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendTopUpProvenanceV4>(
            env,
            &topup_provenance,
            "topUpProvenance",
            KAGEMUSHA_PROVENANCE_MAX_V4,
        )?;
        let maximum_hops = u32::try_from(maximum_hops)
            .ok()
            .filter(|value| {
                *value > 0
                    && *value
                        <= offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2
            })
            .ok_or_else(|| "maximumHops is outside the protocol limit".to_owned())?;
        let block_height = java_positive_u64(block_height, "blockHeight must be positive")?;
        let verified_at_ms = java_positive_u64(
            verified_at_ms,
            "verifiedAtMilliseconds must be positive",
        )?;
        validate_java_kagemusha_topup_provenance_v4(
            &bundle,
            &topup_provenance,
            block_height,
            registry,
        )
        .map_err(|_| {
            "V4 top-up provenance does not match the bundle or installed release".to_owned()
        })?;
        let artifact_binding = bundle.statement.artifact_binding.clone();
        let request = offline::KagemushaRecursiveSpendVerifyRequestV4 {
            bundle,
            recipient_request,
            topup_provenance,
            maximum_hops,
            artifact_binding,
            block_height,
            verified_at_ms,
        };
        let local = KagemushaRecursiveSpendVerifyLocalRequestV4 {
            version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
            request,
        };
        local
            .validate_shape()
            .map_err(|_| "V4 verify request fields are invalid".to_owned())?;
        let archive = norito::to_bytes(&local)
            .map_err(|error| format!("failed to encode V4 verify request: {error}"))?;
        java_byte_array_raw(env, &archive)
    })
}

#[allow(clippy::too_many_arguments)]
fn java_native_kagemusha_build_redeem_request_v4(
    env: &mut JNIEnv<'_>,
    bundle: JByteArray<'_>,
    topup_provenance: JByteArray<'_>,
    opening: JByteArray<'_>,
    membership_witness: JByteArray<'_>,
    recipient: JByteArray<'_>,
    chain_discriminant: jni::sys::jint,
    atomic_units: JByteArray<'_>,
    scale: jint,
    change_opening: JByteArray<'_>,
    change_output_membership: JByteArray<'_>,
    verifier_commitment: JByteArray<'_>,
    operation_id: JByteArray<'_>,
    block_height: jlong,
) -> jbyteArray {
    java_kagemusha_result(env, "V4 redeem request construction", |env| {
        let bundle = java_kagemusha_decode_archive::<KagemushaRecursiveSpendBundleV4>(env, &bundle, "bundle")?;
        validate_kagemusha_bundle_shape_v4(&bundle)
            .map_err(|_| "bundle V4 binding is invalid".to_owned())?;
        let topup_provenance = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendTopUpProvenanceV4>(
            env,
            &topup_provenance,
            "topUpProvenance",
            KAGEMUSHA_PROVENANCE_MAX_V4,
        )?;
        let opening = JavaKagemushaSensitiveOpeningV2 {
            value: java_kagemusha_decode_sensitive_archive::<KagemushaNoteOpeningV2>(
                env, &opening, "opening",
            )?,
        };
        let membership_witness = JavaKagemushaSensitiveMembershipWitnessV2 {
            value: java_kagemusha_decode_sensitive_archive::<KagemushaNoteMembershipWitnessV2>(
                env,
                &membership_witness,
                "membershipWitness",
            )?,
        };
        let chain_discriminant = u16::try_from(chain_discriminant)
            .map_err(|_| "chainDiscriminant must fit in u16".to_owned())?;
        let recipient = parse_account_id_for_chain(
            java_kagemusha_text(env, &recipient, "recipient")?,
            chain_discriminant,
        )
        .map_err(|_| "recipient must be a canonical account address".to_owned())?;
        let public_amount = java_kagemusha_amount(env, &atomic_units, scale)?;
        let change_opening =
            java_kagemusha_optional_opening(env, &change_opening, "changeOpening")?;
        let membership_bytes = Zeroizing::new(
            read_java_byte_array(env, &change_output_membership, "changeOutputMembership")
                .ok_or_else(|| "changeOutputMembership must be bytes".to_owned())?,
        );
        let change_output_membership = if membership_bytes.is_empty() {
            None
        } else {
            Some(
                decode_canonical_kagemusha_sensitive_archive::<KagemushaOutputMembershipPathsV4>(
                    &membership_bytes,
                )
                .map_err(|_| {
                    "changeOutputMembership is not a canonical typed archive".to_owned()
                })?,
            )
        };
        let verifier_commitment =
            java_kagemusha_fixed32(env, &verifier_commitment, "verifierCommitment")?;
        let operation_id = java_kagemusha_fixed32(env, &operation_id, "operationId")?;
        let block_height = java_positive_u64(block_height, "blockHeight must be positive")?;
        let mut local = KagemushaRecursiveSpendRedeemLocalRequestV4 {
            version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
            bundle,
            topup_provenance,
            input_opening: opening.value.clone(),
            input_membership_witness: membership_witness.value.clone(),
            recipient,
            public_amount,
            change_opening: change_opening.as_ref().map(|opening| opening.value.clone()),
            unshield_verifier_id: VerifyingKeyId::new(
                iroha_core::zk::ZK_BACKEND_HALO2_IPA,
                offline::KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2,
            ),
            unshield_verifier_commitment: verifier_commitment,
            block_height,
            operation_id,
            change_output_membership,
        };
        local
            .validate_shape()
            .map_err(|_| "V4 redeem request fields are invalid".to_owned())?;
        let archive_result = norito::to_bytes(&local)
            .map_err(|error| format!("failed to encode V4 redeem request: {error}"));
        local.zeroize();
        let archive = Zeroizing::new(archive_result?);
        java_byte_array_raw(env, archive.as_slice())
    })
}

fn java_kagemusha_lower_hex_32(value: &str, field: &str) -> Result<Vec<u8>, String> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!("{field} must be canonical lowercase 32-byte hex"));
    }
    let digest = hex::decode(value).map_err(|_| format!("{field} is not hexadecimal"))?;
    if digest.iter().all(|byte| *byte == 0) {
        return Err(format!("{field} must be non-zero"));
    }
    Ok(digest)
}

fn java_kagemusha_validate_active_verifier(
    verifier: &offline_api::OfflineActiveTransferVerifier,
    evaluated_height: u64,
    field: &str,
) -> Result<(), String> {
    if verifier.id.backend.is_empty()
        || verifier.id.name.is_empty()
        || verifier.circuit_id.is_empty()
        || verifier.version == 0
        || verifier.max_proof_bytes == 0
    {
        return Err(format!(
            "{field} has incomplete verifier identity or limits"
        ));
    }
    java_kagemusha_lower_hex_32(&verifier.commitment, &format!("{field}.commitment"))?;
    java_kagemusha_lower_hex_32(
        &verifier.public_inputs_schema_hash,
        &format!("{field}.publicInputsSchemaHash"),
    )?;
    if verifier.activation_height > evaluated_height
        || verifier
            .withdrawal_height
            .is_some_and(|withdrawal| withdrawal <= evaluated_height)
    {
        return Err(format!("{field} is not active at the readiness height"));
    }
    if verifier
        .withdrawal_height
        .is_some_and(|withdrawal| withdrawal <= verifier.activation_height)
    {
        return Err(format!("{field} has an invalid activation window"));
    }
    Ok(())
}

fn java_kagemusha_readiness_verifier_archive(
    verifier: Option<&offline_api::OfflineActiveTransferVerifier>,
    evaluated_height: u64,
    field: &str,
) -> Result<Vec<u8>, String> {
    let Some(verifier) = verifier else {
        return Ok(Vec::new());
    };
    java_kagemusha_validate_active_verifier(verifier, evaluated_height, field)?;
    norito::to_bytes(verifier).map_err(|error| format!("failed to encode {field}: {error}"))
}

fn java_kagemusha_authenticated_artifact_set_v4_fields(
    artifact_set: &offline_api::OfflineAuthenticatedArtifactSet,
) -> Result<Vec<Vec<u8>>, String> {
    if !offline::is_kagemusha_portable_identifier(&artifact_set.generation) {
        return Err("artifactSet.generation is not a portable V4 identifier".to_owned());
    }
    let manifest =
        java_kagemusha_lower_hex_32(&artifact_set.manifest_sha256, "artifactSet.manifestSha256")?;
    let release_policy = java_kagemusha_lower_hex_32(
        &artifact_set.release_policy_sha256,
        "artifactSet.releasePolicySha256",
    )?;
    let release_attestation = java_kagemusha_lower_hex_32(
        &artifact_set.release_attestation_sha256,
        "artifactSet.releaseAttestationSha256",
    )?;
    if manifest == release_policy
        || manifest == release_attestation
        || release_policy == release_attestation
    {
        return Err("artifactSet digests must be pairwise distinct".to_owned());
    }
    if artifact_set.activation_height == 0
        || artifact_set.withdrawal_height <= artifact_set.activation_height
    {
        return Err("artifactSet has an invalid activation window".to_owned());
    }
    if artifact_set.max_proof_bytes == 0
        || artifact_set.max_proof_bytes
            > offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_PAIR_ABSOLUTE_MAX_BYTES_V4
    {
        return Err("artifactSet.maxProofBytes exceeds the ABI-21 V4 release limit".to_owned());
    }
    if artifact_set.asset_scale > offline::KAGEMUSHA_SCALED_AMOUNT_MAX_SCALE_V2 {
        return Err("artifactSet.assetScale exceeds the offline payment limit".to_owned());
    }
    Ok(vec![
        artifact_set.generation.as_bytes().to_vec(),
        manifest,
        release_policy,
        release_attestation,
        artifact_set.activation_height.to_string().into_bytes(),
        artifact_set.withdrawal_height.to_string().into_bytes(),
        artifact_set.max_proof_bytes.to_string().into_bytes(),
        artifact_set.asset_scale.to_string().into_bytes(),
    ])
}

fn java_kagemusha_validate_exact_readiness_verifier_role(
    verifier: Option<&offline_api::OfflineActiveTransferVerifier>,
    field: &str,
    expected_name: &str,
    expected_circuit_id: &str,
) -> Result<(), String> {
    let Some(verifier) = verifier else {
        return Ok(());
    };
    if verifier.id.backend != iroha_core::zk::ZK_BACKEND_HALO2_IPA
        || verifier.id.name != expected_name
        || verifier.circuit_id != expected_circuit_id
    {
        return Err(format!(
            "{field} does not identify its exact production verifier role and circuit"
        ));
    }
    Ok(())
}

fn java_kagemusha_project_readiness_v4_fields(
    readiness: offline_api::OfflineReadiness,
) -> Result<Vec<Vec<u8>>, String> {
    if readiness.cash_handoff_capability
        != offline::KAGEMUSHA_CASH_HANDOFF_CAPABILITY_V1
    {
        return Err(
            "cash handoff capability must be the exact cash_handoff_v1 contract".to_owned(),
        );
    }
    if readiness.required_bridge_abi_version
        != offline::KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4
    {
        return Err("required bridge ABI must be the exact ABI-21 V4 contract".to_owned());
    }
    if readiness.max_hops != offline::KAGEMUSHA_RECURSIVE_SPEND_MAX_PEER_HOPS_V2 {
        return Err("maximum hop count does not match the protocol contract".to_owned());
    }
    let parsed_asset_definition =
        AssetDefinitionId::parse_address_literal(&readiness.asset_definition_id)
            .map_err(|_| "asset definition id is not a canonical address literal".to_owned())?;
    if parsed_asset_definition.to_string() != readiness.asset_definition_id {
        return Err("asset definition id is not a canonical address literal".to_owned());
    }
    let block_hash =
        java_kagemusha_lower_hex_32(&readiness.evaluated_block_hash, "evaluatedBlockHash")?;

    for (verifier, field, expected_name, expected_circuit_id) in [
        (
            readiness.active_transfer_verifier.as_ref(),
            "activeTransferVerifier",
            offline::KAGEMUSHA_VERIFIER_ROLE_TRANSFER_V2,
            confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        ),
        (
            readiness.active_topup_shield_verifier.as_ref(),
            "activeTopUpShieldVerifier",
            offline::KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
            confidential_v2::KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
        ),
        (
            readiness.active_unshield_verifier.as_ref(),
            "activeUnshieldVerifier",
            offline::KAGEMUSHA_VERIFIER_ROLE_UNSHIELD_V2,
            confidential_v2::CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
        ),
        (
            readiness.active_recursive_step_eq_verifier.as_ref(),
            "activeRecursiveStepEqVerifier",
            offline::KAGEMUSHA_VERIFIER_ROLE_STEP_EQ_V4,
            offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4,
        ),
        (
            readiness.active_recursive_step_ep_verifier.as_ref(),
            "activeRecursiveStepEpVerifier",
            offline::KAGEMUSHA_VERIFIER_ROLE_STEP_EP_V4,
            offline::KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
        ),
    ] {
        java_kagemusha_validate_exact_readiness_verifier_role(
            verifier,
            field,
            expected_name,
            expected_circuit_id,
        )?;
    }

    let transfer = java_kagemusha_readiness_verifier_archive(
        readiness.active_transfer_verifier.as_ref(),
        readiness.evaluated_block_height,
        "activeTransferVerifier",
    )?;
    let top_up = java_kagemusha_readiness_verifier_archive(
        readiness.active_topup_shield_verifier.as_ref(),
        readiness.evaluated_block_height,
        "activeTopUpShieldVerifier",
    )?;
    let unshield = java_kagemusha_readiness_verifier_archive(
        readiness.active_unshield_verifier.as_ref(),
        readiness.evaluated_block_height,
        "activeUnshieldVerifier",
    )?;
    let step_eq = java_kagemusha_readiness_verifier_archive(
        readiness.active_recursive_step_eq_verifier.as_ref(),
        readiness.evaluated_block_height,
        "activeRecursiveStepEqVerifier",
    )?;
    let step_ep = java_kagemusha_readiness_verifier_archive(
        readiness.active_recursive_step_ep_verifier.as_ref(),
        readiness.evaluated_block_height,
        "activeRecursiveStepEpVerifier",
    )?;

    let active_verifiers = [
        readiness.active_transfer_verifier.as_ref(),
        readiness.active_topup_shield_verifier.as_ref(),
        readiness.active_unshield_verifier.as_ref(),
        readiness.active_recursive_step_eq_verifier.as_ref(),
        readiness.active_recursive_step_ep_verifier.as_ref(),
    ];
    let mut verifier_ids = std::collections::BTreeSet::new();
    let mut commitments = std::collections::BTreeSet::new();
    let mut schema_hashes = std::collections::BTreeSet::new();
    for verifier in active_verifiers.into_iter().flatten() {
        if !verifier_ids.insert((verifier.id.backend.as_str(), verifier.id.name.as_str()))
            || !commitments.insert(verifier.commitment.as_str())
            || !schema_hashes.insert(verifier.public_inputs_schema_hash.as_str())
        {
            return Err("readiness reuses verifier identity across production roles".to_owned());
        }
    }

    let recursive_pair_present = !step_eq.is_empty() && !step_ep.is_empty();
    if step_eq.is_empty() != step_ep.is_empty() {
        return Err("ABI-21 V4 recursive verifiers must be reported atomically".to_owned());
    }
    let artifact_set = match readiness.artifact_set.as_ref() {
        None => {
            if recursive_pair_present {
                return Err("artifactSet is required with the ABI-21 V4 verifier pair".to_owned());
            }
            if readiness.proof_backend_available {
                return Err(
                    "proofBackendAvailable requires an authenticated artifactSet".to_owned(),
                );
            }
            Vec::new()
        }
        Some(artifact_set) => {
            if !recursive_pair_present {
                return Err("artifactSet requires the ABI-21 V4 verifier pair".to_owned());
            }
            java_kagemusha_authenticated_artifact_set_v4_fields(artifact_set)?;
            if artifact_set.activation_height > readiness.evaluated_block_height
                || artifact_set.withdrawal_height <= readiness.evaluated_block_height
            {
                return Err("artifactSet is not active at the readiness height".to_owned());
            }
            if readiness.asset_scale != Some(artifact_set.asset_scale) {
                return Err("artifactSet.assetScale does not bind the live asset scale".to_owned());
            }
            for (field, verifier) in [
                (
                    "activeRecursiveStepEqVerifier",
                    readiness.active_recursive_step_eq_verifier.as_ref(),
                ),
                (
                    "activeRecursiveStepEpVerifier",
                    readiness.active_recursive_step_ep_verifier.as_ref(),
                ),
            ] {
                let verifier = verifier.ok_or_else(|| {
                    format!("{field} is required with the authenticated artifact set")
                })?;
                if verifier.max_proof_bytes != artifact_set.max_proof_bytes
                    || verifier.activation_height != artifact_set.activation_height
                    || verifier.withdrawal_height != Some(artifact_set.withdrawal_height)
                {
                    return Err(format!(
                        "{field} does not bind the artifactSet limit and activation window"
                    ));
                }
            }
            norito::to_bytes(artifact_set)
                .map_err(|error| format!("failed to encode artifactSet: {error}"))?
        }
    };

    let mut blocker_codes = std::collections::BTreeSet::new();
    for blocker in &readiness.blockers {
        let code = blocker.code.as_bytes();
        let code_is_canonical = (1..=64).contains(&code.len())
            && code[0].is_ascii_alphanumeric()
            && code
                .iter()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_');
        if !code_is_canonical
            || blocker.message.is_empty()
            || blocker.message.trim() != blocker.message
            || blocker.message.chars().count() > 1024
            || blocker.message.chars().any(char::is_control)
            || !blocker_codes.insert(blocker.code.as_str())
        {
            return Err("readiness contains a malformed or duplicate blocker".to_owned());
        }
    }
    let blocker_matches_absence = |code: &str, absent: bool| blocker_codes.contains(code) == absent;
    if !blocker_matches_absence("asset_scale_unavailable", readiness.asset_scale.is_none())
        || !blocker_matches_absence(
            "asset_scale_unsupported",
            readiness.asset_scale.is_some_and(|scale| {
                scale > offline::KAGEMUSHA_SCALED_AMOUNT_MAX_SCALE_V2
            }),
        )
        || !blocker_matches_absence("transfer_verifier_unavailable", transfer.is_empty())
        || !blocker_matches_absence("topup_shield_verifier_unavailable", top_up.is_empty())
        || !blocker_matches_absence("unshield_verifier_unavailable", unshield.is_empty())
        || !blocker_matches_absence("recursive_step_eq_verifier_unavailable", step_eq.is_empty())
        || !blocker_matches_absence("recursive_step_ep_verifier_unavailable", step_ep.is_empty())
        || !blocker_matches_absence(
            "proof_backend_unavailable",
            !readiness.proof_backend_available,
        )
    {
        return Err("readiness availability fields contradict the blocker set".to_owned());
    }
    let registry_blocker_count = [
        "recursive_v4_registry_unavailable",
        "recursive_v4_registry_malformed",
    ]
    .into_iter()
    .filter(|code| blocker_codes.contains(code))
    .count();
    if (readiness.artifact_set.is_none() && registry_blocker_count != 1)
        || (readiness.artifact_set.is_some() && registry_blocker_count != 0)
    {
        return Err("artifactSet contradicts the ABI-21 V4 registry blocker set".to_owned());
    }
    let expected_recursive_lineage_supported = readiness.proof_backend_available
        && readiness.artifact_set.is_some()
        && !step_eq.is_empty()
        && !step_ep.is_empty();
    if readiness.recursive_lineage_supported != expected_recursive_lineage_supported {
        return Err(
            "recursiveLineageSupported must equal the exact authenticated ABI-21 lineage conjunction"
                .to_owned(),
        );
    }
    if readiness.recursive_lineage_supported
        == blocker_codes.contains("recursive_lineage_unavailable")
    {
        return Err("recursiveLineageSupported contradicts the blocker set".to_owned());
    }
    let expected_ready = readiness.proof_backend_available
        && readiness.recursive_lineage_supported
        && readiness.artifact_set.is_some()
        && readiness.asset_scale.is_some_and(|scale| {
            scale <= offline::KAGEMUSHA_SCALED_AMOUNT_MAX_SCALE_V2
        })
        && !transfer.is_empty()
        && !top_up.is_empty()
        && !unshield.is_empty()
        && !step_eq.is_empty()
        && !step_ep.is_empty()
        && readiness.blockers.is_empty();
    if readiness.ready != expected_ready {
        return Err("ready must equal the complete ABI-21 runtime conjunction".to_owned());
    }

    let mut fields = vec![
        readiness.cash_handoff_capability.into_bytes(),
        readiness
            .required_bridge_abi_version
            .to_string()
            .into_bytes(),
        readiness.max_hops.to_string().into_bytes(),
        readiness.asset_definition_id.into_bytes(),
        readiness
            .asset_scale
            .map(|scale| scale.to_string().into_bytes())
            .unwrap_or_default(),
        readiness.evaluated_block_height.to_string().into_bytes(),
        block_hash,
        vec![u8::from(readiness.proof_backend_available)],
        vec![u8::from(readiness.recursive_lineage_supported)],
        vec![u8::from(readiness.ready)],
        transfer,
        top_up,
        unshield,
        step_eq,
        step_ep,
        artifact_set,
        readiness.blockers.len().to_string().into_bytes(),
    ];
    for blocker in readiness.blockers {
        fields.push(blocker.code.into_bytes());
        fields.push(blocker.message.into_bytes());
    }
    Ok(fields)
}

fn java_kagemusha_bridge_failure(label: &str, error: BridgeError) -> JavaKagemushaLifecycleFailure {
    match error {
        BridgeError::KagemushaBusy => JavaKagemushaLifecycleFailure::Unavailable(format!(
            "Kagemusha {label} is busy; retry after the active proof completes"
        )),
        KagemushaUnavailableError => {
            JavaKagemushaLifecycleFailure::Unavailable(format!(
                "Kagemusha {label} proof backend is unavailable"
            ))
        }
        KagemushaArtifactError => {
            JavaKagemushaLifecycleFailure::Unavailable(format!(
                "Kagemusha {label} artifact set is unavailable or does not match the request"
            ))
        }
        _ => JavaKagemushaLifecycleFailure::Invalid(format!(
            "Kagemusha {label} request or proof binding was rejected"
        )),
    }
}

fn java_privacy_public_archive(
    payload: &PrivacyCompiledProfileCatalogV1,
    context: &str,
) -> Result<Vec<u8>, String> {
    let mut archive = norito::encode_canonical(payload)
        .map_err(|err| format!("failed to encode {context}: {err}"))?;
    if archive.len() > PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES_V1 {
        archive.fill(0);
        return Err(format!("{context} archive exceeds maximum length"));
    }
    let status = validate_local_privacy_compiled_profile_catalog_archive_v1(&archive);
    if !status.is_valid() {
        archive.fill(0);
        return Err(format!(
            "{context} archive validation failed with status {}",
            status.code()
        ));
    }
    Ok(archive)
}

fn java_privacy_compiled_profile_catalog_archive() -> Result<Vec<u8>, String> {
    let catalog = privacy_compiled_profile_catalog()
        .map_err(|_| "failed to derive local compiled-profile catalog".to_owned())?;
    java_privacy_public_archive(&catalog, "privacy compiled-profile catalog")
}

fn java_privacy_exact12_fixture_bundle_archive() -> Result<Vec<u8>, String> {
    let mut archive = privacy_exact12_fixture_bundle_bytes_v1()
        .map_err(|err| format!("failed to encode exact-12 privacy fixture bundle: {err}"))?;
    if archive.len() > PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1 {
        archive.fill(0);
        return Err("exact-12 privacy fixture bundle exceeds maximum length".to_owned());
    }
    let status = validate_privacy_exact12_fixture_bundle_v1(&archive);
    if !status.is_valid() {
        archive.fill(0);
        return Err(format!(
            "exact-12 privacy fixture bundle validation failed with status {}",
            status.code()
        ));
    }
    Ok(archive)
}

fn java_privacy_validate_exact12_fixture_bundle_bytes(archive: Option<&[u8]>) -> jint {
    let Some(archive) = archive else {
        return PrivacyExact12FixtureBundleValidationStatusV1::NullPointer.code();
    };
    if archive.len() > PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1 {
        return PrivacyExact12FixtureBundleValidationStatusV1::ArchiveTooLarge.code();
    }
    validate_privacy_exact12_fixture_bundle_v1(archive).code()
}

}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativePublicKeyFromPrivate(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativePublicKeyFromPrivate()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, algorithm_code: jint, private_key: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    let result = (|| -> Result<jbyteArray, String> {
        let private_bytes = read_java_byte_array(env, &private_key, "privateKey")
            .ok_or_else(|| "invalid private key bytes".to_string())?;
        let public_bytes = java_public_key_from_private_bytes(algorithm_code, &private_bytes)?;
        java_byte_array_raw(env, &public_bytes)
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeBridgeAbiVersion(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativeBridgeAbiVersion()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jint => {
    CONNECT_NORITO_BRIDGE_ABI_VERSION as jint
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeSignerContractRevision(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativeSignerContractRevision()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jint => {
    native_signer_jni_contract_revision() as jint
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeKeypairFromSeed(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativeKeypairFromSeed()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, algorithm_code: jint, seed: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, String> {
        let seed_bytes = read_java_byte_array(env, &seed, "seed")
            .ok_or_else(|| "invalid seed bytes".to_string())?;
        let (private_bytes, public_bytes) =
            java_keypair_from_seed_bytes(algorithm_code, &seed_bytes)?;
        java_byte_array_pair(env, &private_bytes, &public_bytes)
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeSignDetached(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativeSignDetached()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, algorithm_code: jint, private_key: JByteArray<'_>, message: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    let result = (|| -> Result<jbyteArray, String> {
        let private_bytes = read_java_byte_array(env, &private_key, "privateKey")
            .ok_or_else(|| "invalid private key bytes".to_string())?;
        let message_bytes = read_java_byte_array(env, &message, "message")
            .ok_or_else(|| "invalid message bytes".to_string())?;
        let signature = java_sign_detached_bytes(algorithm_code, &private_bytes, &message_bytes)?;
        java_byte_array_raw(env, &signature)
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeVerifyDetached(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativeVerifyDetached()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, algorithm_code: jint, public_key: JByteArray<'_>, message: JByteArray<'_>, signature: JByteArray<'_>,] -> jboolean => {
    let env = &mut env;
    let result = (|| -> Result<jboolean, String> {
        let public_bytes = read_java_byte_array(env, &public_key, "publicKey")
            .ok_or_else(|| "invalid public key bytes".to_string())?;
        let message_bytes = read_java_byte_array(env, &message, "message")
            .ok_or_else(|| "invalid message bytes".to_string())?;
        let signature_bytes = read_java_byte_array(env, &signature, "signature")
            .ok_or_else(|| "invalid signature bytes".to_string())?;
        let valid = java_verify_detached_bytes(
            algorithm_code,
            &public_bytes,
            &message_bytes,
            &signature_bytes,
        )?;
        Ok(if valid { 1 } else { 0 })
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, 0)
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeEncodeShieldSignedTransaction(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativeEncodeShieldSignedTransaction()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, algorithm_code: jint, chain_id: JByteArray<'_>, chain_discriminant: jint, authority: JByteArray<'_>, creation_time_ms: jlong, ttl_ms: jlong, ttl_present: jboolean, asset: JByteArray<'_>, from_account: JByteArray<'_>, amount: JByteArray<'_>, note_commitment: JByteArray<'_>, payload_ephemeral: JByteArray<'_>, payload_nonce: JByteArray<'_>, payload_ciphertext: JByteArray<'_>, private_key: JByteArray<'_>, fee_payment_json: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, String> {
        if creation_time_ms < 0 || ttl_ms < 0 {
            return Err("creationTimeMs and ttlMs must be non-negative".to_owned());
        }
        let chain_id: ChainId = java_text_array(env, &chain_id, "chainId")?
            .parse()
            .map_err(|_| "invalid chainId".to_owned())?;
        let chain_discriminant = u16::try_from(chain_discriminant)
            .map_err(|_| "chainDiscriminant must fit in u16".to_owned())?;
        let authority = parse_account_id_for_chain(
            java_text_array(env, &authority, "authority")?,
            chain_discriminant,
        )
        .map_err(|_| "invalid authority".to_owned())?;
        let asset_definition = parse_asset_definition(java_text_array(env, &asset, "asset")?)
            .map_err(|_| "invalid asset".to_owned())?;
        let from_account = parse_account_id_for_chain(
            java_text_array(env, &from_account, "from")?,
            chain_discriminant,
        )
        .map_err(|_| "invalid from".to_owned())?;
        let amount = parse_public_quantity(java_text_array(env, &amount, "amount")?)
            .map_err(|_| "invalid amount".to_owned())?;
        let note_commitment = java_fixed_array::<32>(env, &note_commitment, "noteCommitment")?;
        let ephemeral =
            java_fixed_array::<32>(env, &payload_ephemeral, "payloadEphemeralPublicKey")?;
        let nonce = java_fixed_array::<24>(env, &payload_nonce, "payloadNonce")?;
        let ciphertext = read_java_byte_array(env, &payload_ciphertext, "payloadCiphertext")
            .ok_or_else(|| "invalid payload ciphertext".to_owned())?;
        let payload = build_confidential_encrypted_payload(ephemeral, nonce, ciphertext)
            .map_err(|_| "invalid confidential encrypted payload".to_owned())?;
        java_signed_instruction_arrays(
            env,
            algorithm_code,
            chain_id,
            authority,
            (creation_time_ms as u64, ttl_ms, ttl_present),
            (&private_key, &fee_payment_json),
            InstructionBox::from(zk::Shield::new(
                asset_definition,
                from_account,
                amount,
                note_commitment,
                payload,
            )),
        )
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeEncodeUnshieldSignedTransaction(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativeEncodeUnshieldSignedTransaction()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, algorithm_code: jint, chain_id: JByteArray<'_>, chain_discriminant: jint, authority: JByteArray<'_>, creation_time_ms: jlong, ttl_ms: jlong, ttl_present: jboolean, asset: JByteArray<'_>, destination: JByteArray<'_>, public_amount: JByteArray<'_>, inputs: JByteArray<'_>, outputs: JByteArray<'_>, proof_json: JByteArray<'_>, root_hint: JByteArray<'_>, private_key: JByteArray<'_>, fee_payment_json: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, String> {
        if creation_time_ms < 0 || ttl_ms < 0 {
            return Err("creationTimeMs and ttlMs must be non-negative".to_owned());
        }
        let chain_id: ChainId = java_text_array(env, &chain_id, "chainId")?
            .parse()
            .map_err(|_| "invalid chainId".to_owned())?;
        let chain_discriminant = u16::try_from(chain_discriminant)
            .map_err(|_| "chainDiscriminant must fit in u16".to_owned())?;
        let authority = parse_account_id_for_chain(
            java_text_array(env, &authority, "authority")?,
            chain_discriminant,
        )
        .map_err(|_| "invalid authority".to_owned())?;
        let asset_definition = parse_asset_definition(java_text_array(env, &asset, "asset")?)
            .map_err(|_| "invalid asset".to_owned())?;
        let destination = parse_account_id_for_chain(
            java_text_array(env, &destination, "to")?,
            chain_discriminant,
        )
        .map_err(|_| "invalid to".to_owned())?;
        let public_amount =
            parse_public_quantity(java_text_array(env, &public_amount, "publicAmount")?)
                .map_err(|_| "invalid publicAmount".to_owned())?;
        let inputs_bytes = read_java_byte_array(env, &inputs, "inputs")
            .ok_or_else(|| "invalid inputs".to_owned())?;
        let outputs_bytes = read_java_byte_array(env, &outputs, "outputs")
            .ok_or_else(|| "invalid outputs".to_owned())?;
        let inputs = java_fixed_32_chunks(&inputs_bytes, true, "inputs")?;
        let outputs = java_fixed_32_chunks(&outputs_bytes, false, "outputs")?;
        let proof_bytes = read_java_byte_array_bounded(
            env,
            &proof_json,
            "proofJson",
            PROOF_ATTACHMENT_JSON_MAX_BYTES_V1,
        )
        .ok_or_else(|| "invalid proofJson".to_owned())?;
        let proof = parse_proof_attachment_from_json_slice(&proof_bytes)
            .map_err(|_| "invalid proof attachment".to_owned())?;
        let root_hint_bytes = read_java_byte_array(env, &root_hint, "rootHint")
            .ok_or_else(|| "invalid rootHint".to_owned())?;
        let root_hint = java_optional_root_hint(&root_hint_bytes)?;
        java_signed_instruction_arrays(
            env,
            algorithm_code,
            chain_id,
            authority,
            (creation_time_ms as u64, ttl_ms, ttl_present),
            (&private_key, &fee_payment_json),
            InstructionBox::from(zk::Unshield::new_with_outputs(
                asset_definition,
                destination,
                public_amount,
                inputs,
                outputs,
                proof,
                root_hint,
            )),
        )
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeEncodeRegisterZkAssetSignedTransaction(), fn Java_org_hyperledger_iroha_android_crypto_NativeSignerBridge_nativeEncodeRegisterZkAssetSignedTransaction()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, algorithm_code: jint, chain_id: JByteArray<'_>, chain_discriminant: jint, authority: JByteArray<'_>, creation_time_ms: jlong, ttl_ms: jlong, ttl_present: jboolean, asset: JByteArray<'_>, mode_code: jint, allow_shield: jboolean, allow_unshield: jboolean, vk_transfer: JByteArray<'_>, vk_transfer_present: jboolean, vk_unshield: JByteArray<'_>, vk_unshield_present: jboolean, vk_shield: JByteArray<'_>, vk_shield_present: jboolean, private_key: JByteArray<'_>, fee_payment_json: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, String> {
        if creation_time_ms < 0 || ttl_ms < 0 {
            return Err("creationTimeMs and ttlMs must be non-negative".to_owned());
        }
        let chain_id: ChainId = java_text_array(env, &chain_id, "chainId")?
            .parse()
            .map_err(|_| "invalid chainId".to_owned())?;
        let chain_discriminant = u16::try_from(chain_discriminant)
            .map_err(|_| "chainDiscriminant must fit in u16".to_owned())?;
        let authority = parse_account_id_for_chain(
            java_text_array(env, &authority, "authority")?,
            chain_discriminant,
        )
        .map_err(|_| "invalid authority".to_owned())?;
        let asset_definition = parse_asset_definition(java_text_array(env, &asset, "asset")?)
            .map_err(|_| "invalid asset".to_owned())?;
        let mode = java_zk_asset_mode_from_code(mode_code)?;
        let vk_transfer = java_verifying_key_id(
            java_optional_text_array(
                env,
                &vk_transfer,
                vk_transfer_present,
                "transferVerifyingKey",
            )?,
            "transferVerifyingKey",
        )?;
        let vk_unshield = java_verifying_key_id(
            java_optional_text_array(
                env,
                &vk_unshield,
                vk_unshield_present,
                "unshieldVerifyingKey",
            )?,
            "unshieldVerifyingKey",
        )?;
        let vk_shield = java_verifying_key_id(
            java_optional_text_array(env, &vk_shield, vk_shield_present, "shieldVerifyingKey")?,
            "shieldVerifyingKey",
        )?;
        let register = zk::RegisterZkAsset::new(
            asset_definition,
            mode,
            allow_shield != 0,
            allow_unshield != 0,
            vk_transfer,
            vk_unshield,
            vk_shield,
        );
        java_signed_instruction_arrays(
            env,
            algorithm_code,
            chain_id,
            authority,
            (creation_time_ms as u64, ttl_ms, ttl_present),
            (&private_key, &fee_payment_json),
            InstructionBox::from(register),
        )
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_privacy_PrivacyNativeBridge_nativeBridgeAbiVersion(), fn Java_org_hyperledger_iroha_android_privacy_PrivacyNativeBridge_nativeBridgeAbiVersion()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jint => {
    CONNECT_NORITO_BRIDGE_ABI_VERSION as jint
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_privacy_PrivacyNativeBridge_nativeCompiledProfileCatalog(), fn Java_org_hyperledger_iroha_android_privacy_PrivacyNativeBridge_nativeCompiledProfileCatalog()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>,] -> jbyteArray => {
    let env = &mut env;
    let result = (|| -> Result<jbyteArray, String> {
        let mut archive = java_privacy_compiled_profile_catalog_archive()?;
        let array_result = env
            .byte_array_from_slice(&archive)
            .map_err(|err| err.to_string());
        archive.fill(0);
        let array = array_result?;
        Ok(array.into_raw())
    })();
    java_result_or_throw(env, result, throw_java_illegal_state, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_privacy_PrivacyNativeBridge_nativeValidateCompiledProfileCatalog(), fn Java_org_hyperledger_iroha_android_privacy_PrivacyNativeBridge_nativeValidateCompiledProfileCatalog()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, archive: JByteArray<'_>,] -> jint => {
    let env = &mut env;
    if archive.is_null() {
        return PrivacyCompiledProfileCatalogArchiveValidationStatusV1::NullPointer.code();
    }
    let archive_len = match env.get_array_length(&archive) {
        Ok(value) => match usize::try_from(value) {
            Ok(value) => value,
            Err(_) => {
                return PrivacyCompiledProfileCatalogArchiveValidationStatusV1::ArchiveTooLarge
                    .code();
            }
        },
        Err(_) => {
            return PrivacyCompiledProfileCatalogArchiveValidationStatusV1::MalformedArchive.code();
        }
    };
    if archive_len > PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES_V1 {
        return PrivacyCompiledProfileCatalogArchiveValidationStatusV1::ArchiveTooLarge.code();
    }
    match env.convert_byte_array(&archive) {
        Ok(bytes) => validate_local_privacy_compiled_profile_catalog_archive_v1(&bytes).code(),
        Err(_) => PrivacyCompiledProfileCatalogArchiveValidationStatusV1::MalformedArchive.code(),
    }
}
}

jni_platform_dual_export! {
    /// Return the canonical exact-12 privacy fixture bundle to the Kotlin/JVM SDK.
    [fn Java_org_hyperledger_iroha_sdk_privacy_PrivacyNativeBridge_nativeExact12FixtureBundle(), fn Java_org_hyperledger_iroha_android_privacy_PrivacyNativeBridge_nativeExact12FixtureBundle()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>,] -> jbyteArray => {
    let env = &mut env;
    let result = (|| -> Result<jbyteArray, String> {
        let mut archive = java_privacy_exact12_fixture_bundle_archive()?;
        let array_result = env
            .byte_array_from_slice(&archive)
            .map_err(|err| err.to_string());
        archive.fill(0);
        let array = array_result?;
        Ok(array.into_raw())
    })();
    java_result_or_throw(env, result, throw_java_illegal_state, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    /// Validate an exact-12 privacy fixture bundle for the Kotlin/JVM SDK.
    [fn Java_org_hyperledger_iroha_sdk_privacy_PrivacyNativeBridge_nativeValidateExact12FixtureBundle(), fn Java_org_hyperledger_iroha_android_privacy_PrivacyNativeBridge_nativeValidateExact12FixtureBundle()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, archive: JByteArray<'_>,] -> jint => {
    let env = &mut env;
    if archive.is_null() {
        return java_privacy_validate_exact12_fixture_bundle_bytes(None);
    }
    let archive_len = match env.get_array_length(&archive) {
        Ok(value) => match usize::try_from(value) {
            Ok(value) => value,
            Err(_) => {
                return PrivacyExact12FixtureBundleValidationStatusV1::ArchiveTooLarge.code();
            }
        },
        Err(_) => return PrivacyExact12FixtureBundleValidationStatusV1::MalformedArchive.code(),
    };
    if archive_len > PRIVACY_EXACT12_FIXTURE_BUNDLE_MAX_BYTES_V1 {
        return PrivacyExact12FixtureBundleValidationStatusV1::ArchiveTooLarge.code();
    }
    match env.convert_byte_array(&archive) {
        Ok(bytes) => java_privacy_validate_exact12_fixture_bundle_bytes(Some(&bytes)),
        Err(_) => PrivacyExact12FixtureBundleValidationStatusV1::MalformedArchive.code(),
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeBridgeAbiVersion(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeBridgeAbiVersion()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jint => {
    CONNECT_NORITO_BRIDGE_ABI_VERSION as jint
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeHasGovernanceDagSymbols(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeHasGovernanceDagSymbols()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jboolean => {
    JNI_TRUE
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeHasGovernanceLogNodeSymbols(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeHasGovernanceLogNodeSymbols()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jboolean => {
    JNI_TRUE
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeHasFixtureBundleSymbols(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeHasFixtureBundleSymbols()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jboolean => {
    JNI_TRUE
}
}

jni_platform_dual_export! {
    #[doc = "Reports that the Kotlin/JVM ABI contains appeal-finance validator symbols.\n\n# Safety\nThe JVM must supply valid JNI references for the duration of this call."]
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeHasAppealFinanceSymbols(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeHasAppealFinanceSymbols()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jboolean => {
    JNI_TRUE
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidateOrderbookPayloadJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidateOrderbookPayloadJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, kind: jint, payload: JByteArray<'_>, label: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_payload_json(
        &mut env,
        kind,
        payload,
        label,
        generated_at,
        "orderbook",
        sorafs_ffi::sorafs_reference_validate_orderbook_json,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidatePopPayloadJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidatePopPayloadJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, kind: jint, payload: JByteArray<'_>, label: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_payload_json(
        &mut env,
        kind,
        payload,
        label,
        generated_at,
        "PoP",
        sorafs_ffi::sorafs_reference_validate_pop_json,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidateHedgingPayloadJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidateHedgingPayloadJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, kind: jint, payload: JByteArray<'_>, label: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_payload_json(
        &mut env,
        kind,
        payload,
        label,
        generated_at,
        "hedging",
        sorafs_ffi::sorafs_reference_validate_hedging_json,
    )
}
}

jni_platform_dual_export! {
    #[doc = "JNI entrypoint for Kotlin/JVM appeal-finance `CancelAssetLock` validation.\n\n# Safety\nThe JVM must supply valid JNI references for the duration of this call."]
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidateAppealFinanceCancelAssetLockJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidateAppealFinanceCancelAssetLockJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, payload: JByteArray<'_>, label: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_appeal_finance_cancel_asset_lock_json(
        &mut env,
        payload,
        label,
        generated_at,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidateFixtureBundleJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidateFixtureBundleJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, kinds: JByteArray<'_>, payloads: JObjectArray<'_>, labels: JObjectArray<'_>, now: jlong, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_fixture_bundle_json(
        &mut env,
        kinds,
        payloads,
        labels,
        now,
        generated_at,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidateGovernanceLogNodeJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidateGovernanceLogNodeJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, payload: JByteArray<'_>, label: JByteArray<'_>, expected_node_cid: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_governance_log_node_json(
        &mut env,
        payload,
        label,
        expected_node_cid,
        generated_at,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidateGovernanceDagBlockJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidateGovernanceDagBlockJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, payload: JByteArray<'_>, label: JByteArray<'_>, expected_block_cid: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_governance_dag_block_json(
        &mut env,
        payload,
        label,
        expected_block_cid,
        generated_at,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidateGovernanceDagHeadChainJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidateGovernanceDagHeadChainJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, head: JByteArray<'_>, head_label: JByteArray<'_>, blocks: JObjectArray<'_>, block_labels: JObjectArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_governance_dag_head_chain_json(
        &mut env,
        head,
        head_label,
        blocks,
        block_labels,
        generated_at,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeSignOrderbookPayload(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeSignOrderbookPayload()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, kind: jint, payload: JByteArray<'_>, private_key: JByteArray<'_>,] -> jbyteArray => {
    java_sorafs_reference_sign_orderbook_payload(&mut env, kind, payload, private_key)
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeDeriveOrderbookOrderId(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeDeriveOrderbookOrderId()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, owner_account: JByteArray<'_>, nonce: jlong,] -> jbyteArray => {
    java_sorafs_reference_derive_orderbook_order_id(&mut env, owner_account, nonce)
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeBuildSignedOrderbookOrderRequest(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeBuildSignedOrderbookOrderRequest()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, order_id: JByteArray<'_>, side: jint, tier: jint, price_per_gib: JByteArray<'_>, quantity_gib: jlong, remaining_gib: jlong, owner_account: JByteArray<'_>, provider_id: JByteArray<'_>, expiry_unix: jlong, nonce: jlong, maker_fee_bps: jint, taker_fee_bps: jint, private_key: JByteArray<'_>,] -> jbyteArray => {
    java_sorafs_reference_build_signed_orderbook_order_request(
        &mut env,
        JavaSorafsOrderbookOrderRequestArrays {
            order_id,
            side,
            tier,
            price_per_gib,
            quantity_gib,
            remaining_gib,
            owner_account,
            provider_id,
            expiry_unix,
            nonce,
            maker_fee_bps,
            taker_fee_bps,
            private_key,
        },
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeBuildSignedOrderbookOrderCancel(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeBuildSignedOrderbookOrderCancel()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, order_id: JByteArray<'_>, owner_account: JByteArray<'_>, reason: jint, nonce: jlong, private_key: JByteArray<'_>,] -> jbyteArray => {
    java_sorafs_reference_build_signed_orderbook_order_cancel(
        &mut env,
        order_id,
        owner_account,
        reason,
        nonce,
        private_key,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeBuildSignedOrderbookSettlementReceipt(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeBuildSignedOrderbookSettlementReceipt()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, receipt_id: JByteArray<'_>, channel_id: JByteArray<'_>, trade_id: JByteArray<'_>, range_start: jlong, range_end: jlong, chunk_hash: JByteArray<'_>, bytes_delivered: jlong, xor_debited: JByteArray<'_>, provider_credit: JByteArray<'_>, fee_amount: JByteArray<'_>, issued_at_unix: jlong, private_key: JByteArray<'_>,] -> jbyteArray => {
    java_sorafs_reference_build_signed_orderbook_settlement_receipt(
        &mut env,
        JavaSorafsOrderbookSettlementReceiptArrays {
            receipt_id,
            channel_id,
            trade_id,
            range_start,
            range_end,
            chunk_hash,
            bytes_delivered,
            xor_debited,
            provider_credit,
            fee_amount,
            issued_at_unix,
            private_key,
        },
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidatePdpPayloadJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidatePdpPayloadJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, kind: jint, payload: JByteArray<'_>, label: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_pdp_payload_json(&mut env, kind, payload, label, generated_at)
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidatePdpCommitmentChallengeJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidatePdpCommitmentChallengeJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, commitment: JByteArray<'_>, commitment_label: JByteArray<'_>, challenge: JByteArray<'_>, challenge_label: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_pdp_commitment_challenge_json(
        &mut env,
        commitment,
        commitment_label,
        challenge,
        challenge_label,
        generated_at,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidatePdpChallengeProofJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidatePdpChallengeProofJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, challenge: JByteArray<'_>, challenge_label: JByteArray<'_>, proof: JByteArray<'_>, proof_label: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_pdp_challenge_proof_json(
        &mut env,
        challenge,
        challenge_label,
        proof,
        proof_label,
        generated_at,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_sorafs_SorafsReferenceValidators_nativeValidatePdpBundleJson(), fn Java_org_hyperledger_iroha_android_sorafs_SorafsReferenceValidators_nativeValidatePdpBundleJson()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, commitment: JByteArray<'_>, commitment_label: JByteArray<'_>, challenge: JByteArray<'_>, challenge_label: JByteArray<'_>, proof: JByteArray<'_>, proof_label: JByteArray<'_>, generated_at: jlong,] -> jbyteArray => {
    java_sorafs_reference_validate_pdp_bundle_json(
        &mut env,
        JavaSorafsPdpBundleArrays {
            commitment,
            commitment_label,
            challenge,
            challenge_label,
            proof,
            proof_label,
        },
        generated_at,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBridgeAbiVersion(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBridgeAbiVersion()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jint => {
    CONNECT_NORITO_BRIDGE_ABI_VERSION as jint
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePastaCycleV4BackendAvailable(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePastaCycleV4BackendAvailable()]
    args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jboolean => {
    // This is an explicit readiness answer, not a symbol-presence probe. It
    // must stay aligned with the native V4 capability archive: merely linking
    // the symbol or retaining a partially installed release is insufficient.
    let available = offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE
        && kagemusha_recursive_spend_installed_artifact_set_registry_v4()
            .lock()
            .ok()
            .and_then(|installed| installed.clone())
            .is_some_and(|installed| installed.validate_live_inventory().is_ok());
    if available {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeArtifactBeginV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeArtifactBeginV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, manifest_norito: JByteArray<'_>, manifest_sha256: JByteArray<'_>, artifact_sha256: JByteArray<'_>,] -> jlong => {
    let env = &mut env;
    let result = (|| -> Result<jlong, (bool, String)> {
        let manifest = read_java_byte_array_bounded(
            env,
            &manifest_norito,
            "manifestNorito",
            KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4 as usize,
        )
        .ok_or_else(|| (true, "invalid Kagemusha V4 manifest bytes".to_owned()))?;
        let manifest_digest = read_java_byte_array_bounded(
            env,
            &manifest_sha256,
            "manifestSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .ok_or_else(|| (true, "invalid Kagemusha V4 manifest digest".to_owned()))?;
        let artifact_digest = read_java_byte_array_bounded(
            env,
            &artifact_sha256,
            "artifactSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .ok_or_else(|| (true, "invalid Kagemusha V4 artifact digest".to_owned()))?;
        if manifest.is_empty() || manifest_digest.len() != 32 || artifact_digest.len() != 32 {
            return Err((
                true,
                "Kagemusha V4 begin requires a manifest and exact SHA-256 digests".to_owned(),
            ));
        }
        let mut handle = 0_u64;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_artifact_begin_v4(
                manifest.as_ptr(),
                c_ulong::try_from(manifest.len()).map_err(|_| {
                    (
                        true,
                        "Kagemusha V4 manifest exceeds the native range".to_owned(),
                    )
                })?,
                manifest_digest.as_ptr(),
                32,
                artifact_digest.as_ptr(),
                32,
                &mut handle,
            )
        };
        if status == 0 && handle != 0 {
            return i64::try_from(handle).map_err(|_| {
                (
                    false,
                    "Kagemusha V4 artifact handle exceeds the JNI range".to_owned(),
                )
            });
        }
        Err((
            status == ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_ARTIFACT,
            format!("Kagemusha V4 artifact begin rejected with native status {status}"),
        ))
    })();
    match result {
        Ok(handle) => handle,
        Err((true, message)) => {
            throw_java_illegal_argument(env, message);
            0
        }
        Err((false, message)) => {
            throw_java_illegal_state(env, message);
            0
        }
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeArtifactWriteV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeArtifactWriteV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, handle: jlong, chunk: JByteArray<'_>,] => {
    let env = &mut env;
    let result = (|| -> Result<(), String> {
        let handle = java_positive_u64(handle, "Kagemusha V4 artifact handle must be positive")?;
        let chunk = read_java_byte_array_bounded(
            env,
            &chunk,
            "chunk",
            KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_JNI_MAX_CHUNK_BYTES_V4,
        )
        .ok_or_else(|| "Kagemusha V4 artifact chunk is invalid".to_owned())?;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_artifact_write_v4(
                handle,
                chunk.as_ptr(),
                c_ulong::try_from(chunk.len())
                    .map_err(|_| "Kagemusha V4 chunk exceeds the native range".to_owned())?,
            )
        };
        java_native_status(status, "Kagemusha V4 artifact write")
    })();
    if let Err(message) = result {
        throw_java_illegal_state(env, message);
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeArtifactFinalizeV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeArtifactFinalizeV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, handle: jlong,] => {
    java_native_kagemusha_artifact_finish_v4(&mut env, handle, false);
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeArtifactCancelV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeArtifactCancelV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, handle: jlong,] => {
    java_native_kagemusha_artifact_finish_v4(&mut env, handle, true);
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeArtifactSetInstallV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeArtifactSetInstallV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, manifest_norito: JByteArray<'_>, manifest_sha256: JByteArray<'_>, trusted_policy_norito: JByteArray<'_>, release_attestation_norito: JByteArray<'_>, benchmark_evidence: JByteArray<'_>, cryptographic_review: JByteArray<'_>, promotion_record_norito: JByteArray<'_>, handles: JLongArray<'_>,] => {
    let env = &mut env;
    let result = (|| -> Result<(), String> {
        let _permit = try_preacquire_kagemusha_heavy_proof_permit_v4().map_err(|_| {
            "Kagemusha V4 artifact-set install is busy; retry after the active proof completes"
                .to_owned()
        })?;
        let manifest = read_java_byte_array_bounded(
            env,
            &manifest_norito,
            "manifestNorito",
            KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha V4 manifest".to_owned())?;
        let manifest_digest = read_java_byte_array_bounded(
            env,
            &manifest_sha256,
            "manifestSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .ok_or_else(|| "invalid Kagemusha V4 manifest digest".to_owned())?;
        let policy = read_java_byte_array_bounded(
            env,
            &trusted_policy_norito,
            "trustedPolicyNorito",
            KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_POLICY_BYTES_V1 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha V4 trusted policy".to_owned())?;
        let attestation = read_java_byte_array_bounded(
            env,
            &release_attestation_norito,
            "releaseAttestationNorito",
            KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_ATTESTATION_BYTES_V1 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha V4 release attestation".to_owned())?;
        let benchmark = read_java_byte_array_bounded(
            env,
            &benchmark_evidence,
            "benchmarkEvidence",
            KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha V4 benchmark evidence".to_owned())?;
        let review = read_java_byte_array_bounded(
            env,
            &cryptographic_review,
            "cryptographicReview",
            KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_EVIDENCE_BYTES_V1 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha V4 cryptographic review".to_owned())?;
        let promotion = read_java_byte_array_bounded(
            env,
            &promotion_record_norito,
            "promotionRecordNorito",
            KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_PROMOTION_BYTES_V4 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha V4 promotion record".to_owned())?;
        if manifest.is_empty()
            || manifest_digest.len() != 32
            || policy.is_empty()
            || attestation.is_empty()
            || benchmark.is_empty()
            || review.is_empty()
            || promotion.is_empty()
            || promotion.len()
                > offline::KAGEMUSHA_RECURSIVE_SPEND_RELEASE_MAX_PROMOTION_BYTES_V4
        {
            return Err(
                "Kagemusha V4 install requires every authenticated release input".to_owned(),
            );
        }
        if env
            .get_array_length(&handles)
            .map_err(|error| format!("failed to read Kagemusha V4 handles: {error}"))?
            != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 as i32
        {
            return Err("Kagemusha V4 install requires exactly eight handles".to_owned());
        }
        let mut jni_handles = [0_i64; KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4];
        env.get_long_array_region(&handles, 0, &mut jni_handles)
            .map_err(|error| format!("failed to read Kagemusha V4 handles: {error}"))?;
        let mut native_handles = [0_u64; KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4];
        for (native, handle) in native_handles.iter_mut().zip(jni_handles) {
            *native = java_positive_u64(
                handle,
                "Kagemusha V4 artifact handles must be positive",
            )?;
        }
        let lengths = [
            manifest.len(),
            policy.len(),
            attestation.len(),
            benchmark.len(),
            review.len(),
            promotion.len(),
        ]
        .map(c_ulong::try_from);
        let [
            manifest_len,
            policy_len,
            attestation_len,
            benchmark_len,
            review_len,
            promotion_len,
        ] = lengths;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_artifact_set_install_v4(
                manifest.as_ptr(),
                manifest_len.map_err(|_| "V4 manifest exceeds native range".to_owned())?,
                manifest_digest.as_ptr(),
                32,
                policy.as_ptr(),
                policy_len.map_err(|_| "V4 policy exceeds native range".to_owned())?,
                attestation.as_ptr(),
                attestation_len.map_err(|_| "V4 attestation exceeds native range".to_owned())?,
                benchmark.as_ptr(),
                benchmark_len.map_err(|_| "V4 benchmark exceeds native range".to_owned())?,
                review.as_ptr(),
                review_len.map_err(|_| "V4 review exceeds native range".to_owned())?,
                promotion.as_ptr(),
                promotion_len.map_err(|_| "V4 promotion record exceeds native range".to_owned())?,
                native_handles.as_ptr(),
                KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 as c_ulong,
            )
        };
        java_native_status(status, "Kagemusha V4 artifact-set install")
    })();
    if let Err(message) = result {
        throw_java_illegal_state(env, message);
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeArtifactSetIsInstalledV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeArtifactSetIsInstalledV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, manifest_norito: JByteArray<'_>, manifest_sha256: JByteArray<'_>,] -> jboolean => {
    let env = &mut env;
    let result = (|| -> Result<bool, String> {
        let manifest = read_java_byte_array_bounded(
            env,
            &manifest_norito,
            "manifestNorito",
            KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha V4 manifest".to_owned())?;
        let digest = read_java_byte_array_bounded(
            env,
            &manifest_sha256,
            "manifestSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .filter(|digest| digest.len() == KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4)
        .ok_or_else(|| "invalid Kagemusha V4 manifest digest".to_owned())?;
        let mut installed = 0_u8;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_artifact_set_is_installed_v4(
                manifest.as_ptr(),
                c_ulong::try_from(manifest.len())
                    .map_err(|_| "V4 manifest exceeds native range".to_owned())?,
                digest.as_ptr(),
                32,
                &mut installed,
            )
        };
        if status != 0 || installed > 1 {
            return Err(format!(
                "Kagemusha V4 installed check rejected with native status {status}"
            ));
        }
        Ok(installed == 1)
    })();
    match result {
        Ok(true) => JNI_TRUE,
        Ok(false) => JNI_FALSE,
        Err(message) => {
            throw_java_illegal_state(env, message);
            JNI_FALSE
        }
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeInstalledManifestSha256V4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeInstalledManifestSha256V4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>,] -> jbyteArray => {
    let env = &mut env;
    let mut digest = [0_u8; 32];
    let status = unsafe {
        connect_norito_kagemusha_recursive_spend_installed_manifest_sha256_v4(
            digest.as_mut_ptr(),
            digest.len() as c_ulong,
        )
    };
    if status != 0 {
        throw_java_illegal_state(
            env,
            format!("Kagemusha V4 installed release is unavailable (native status {status})"),
        );
        return std::ptr::null_mut();
    }
    match env.byte_array_from_slice(&digest) {
        Ok(array) => array.into_raw(),
        Err(error) => {
            throw_java_illegal_state(
                env,
                format!("failed to copy Kagemusha V4 manifest digest: {error}"),
            );
            std::ptr::null_mut()
        }
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildArtifactBindingV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildArtifactBindingV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, manifest_norito: JByteArray<'_>, manifest_sha256: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "V4 artifact binding", |env| {
        let manifest_bytes = read_java_byte_array_bounded(
            env,
            &manifest_norito,
            "manifestNorito",
            KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_MAX_MANIFEST_BYTES_V4 as usize,
        )
        .ok_or_else(|| "manifestNorito is invalid".to_owned())?;
        let manifest = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendArtifactManifestV4>(&manifest_bytes)
        .map_err(|_| "manifestNorito is not canonical V4".to_owned())?;
        manifest
            .validate()
            .map_err(|_| "manifestNorito is invalid".to_owned())?;
        let digest = read_java_byte_array_bounded(
            env,
            &manifest_sha256,
            "manifestSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .filter(|bytes| bytes.len() == KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4)
        .ok_or_else(|| "manifestSha256 must contain exactly 32 bytes".to_owned())?;
        let digest: [u8; 32] = digest
            .try_into()
            .map_err(|_| "manifestSha256 must contain exactly 32 bytes".to_owned())?;
        if digest == [0; 32] || digest != <[u8; 32]>::from(Sha256::digest(&manifest_bytes)) {
            return Err("manifestSha256 does not identify manifestNorito".to_owned());
        }
        let binding = KagemushaRecursiveSpendArtifactBindingV4 {
            version: offline::KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
            generation: manifest.generation,
            manifest_sha256: digest,
        };
        binding
            .validate()
            .map_err(|_| "derived V4 artifact binding is invalid".to_owned())?;
        let archive = norito::to_bytes(&binding)
            .map_err(|error| format!("failed to encode V4 artifact binding: {error}"))?;
        java_byte_array_raw(env, &archive)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeArtifactSetUninstallV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeArtifactSetUninstallV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, manifest_sha256: JByteArray<'_>,] => {
    let env = &mut env;
    let result = (|| -> Result<(), String> {
        let digest = read_java_byte_array_bounded(
            env,
            &manifest_sha256,
            "manifestSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .filter(|digest| digest.len() == KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4)
        .ok_or_else(|| "invalid Kagemusha V4 manifest digest".to_owned())?;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_artifact_set_uninstall_v4(digest.as_ptr(), 32)
        };
        java_native_status(status, "Kagemusha V4 uninstall")
    })();
    if let Err(message) = result {
        throw_java_illegal_state(env, message);
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeInitSpendV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeInitSpendV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request_norito: JByteArray<'_>,] -> jbyteArray => {
    java_native_kagemusha_lifecycle_archive_v4(
        &mut env,
        request_norito,
        "V4 init spend",
        KAGEMUSHA_INIT_LOCAL_MAX_V4,
        &mut |request_ptr, request_len, output, output_len| unsafe {
            connect_norito_kagemusha_recursive_spend_init_v4(
                request_ptr,
                request_len,
                output,
                output_len,
            )
        },
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeAppendSpendV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeAppendSpendV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request_norito: JByteArray<'_>, recipient_request_norito: JByteArray<'_>, verified_at_ms: jlong,] -> jbyteArray => {
    let env = &mut env;
    let _permit = match try_preacquire_kagemusha_heavy_proof_permit_v4() {
        Ok(permit) => permit,
        Err(error) => {
            let message = match java_kagemusha_lifecycle_status("V4 append spend", error.code()) {
                JavaKagemushaLifecycleFailure::Invalid(message)
                | JavaKagemushaLifecycleFailure::Unavailable(message) => message,
            };
            throw_java_illegal_state(env, message);
            return std::ptr::null_mut();
        }
    };
    let recipient = match read_java_byte_array_bounded(
        env,
        &recipient_request_norito,
        "recipientRequestNorito",
        KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V2,
    ) {
        Some(bytes) => bytes,
        _ => {
            throw_java_illegal_argument(
                env,
                format!(
                    "recipientRequestNorito must contain 1..{KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V2} bytes"
                ),
            );
            return std::ptr::null_mut();
        }
    };
    let verified_at_ms = match u64::try_from(verified_at_ms)
        .ok()
        .filter(|value| *value != 0)
    {
        Some(value) => value,
        None => {
            throw_java_illegal_argument(env, "verifiedAtMilliseconds must be positive".to_owned());
            return std::ptr::null_mut();
        }
    };
    let recipient_len = match c_ulong::try_from(recipient.len()) {
        Ok(length) => length,
        Err(_) => {
            throw_java_illegal_argument(
                env,
                "recipientRequestNorito length exceeds the native range".to_owned(),
            );
            return std::ptr::null_mut();
        }
    };
    java_native_kagemusha_lifecycle_archive_v4(
        env,
        request_norito,
        "V4 append spend",
        KAGEMUSHA_APPEND_LOCAL_MAX_V4,
        &mut |request_ptr, request_len, output, output_len| unsafe {
            connect_norito_kagemusha_recursive_spend_append_v4(
                request_ptr,
                request_len,
                recipient.as_ptr(),
                recipient_len,
                verified_at_ms,
                output,
                output_len,
            )
        },
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeVerifySpendV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeVerifySpendV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request_norito: JByteArray<'_>,] -> jbyteArray => {
    java_native_kagemusha_lifecycle_archive_v4(
        &mut env,
        request_norito,
        "V4 verify spend",
        KAGEMUSHA_VERIFY_LOCAL_MAX_V4,
        &mut |request_ptr, request_len, output, output_len| unsafe {
            connect_norito_kagemusha_recursive_spend_verify_v4(
                request_ptr,
                request_len,
                output,
                output_len,
            )
        },
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildRedeemV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildRedeemV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request_norito: JByteArray<'_>,] -> jbyteArray => {
    java_native_kagemusha_lifecycle_archive_v4(
        &mut env,
        request_norito,
        "V4 build redeem",
        KAGEMUSHA_REDEEM_LOCAL_MAX_V4,
        &mut |request_ptr, request_len, output, output_len| unsafe {
            connect_norito_kagemusha_recursive_spend_redeem_v4(
                request_ptr,
                request_len,
                output,
                output_len,
            )
        },
    )
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePrepareRecipientRequestV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePrepareRecipientRequestV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, chain_id: JByteArray<'_>, chain_discriminant: jint, asset: JByteArray<'_>, atomic_units: JByteArray<'_>, scale: jint, recipient: JByteArray<'_>, receiver_device_id: JByteArray<'_>, receiver_public_key: JByteArray<'_>, request_id: JByteArray<'_>, issued_at_ms: jlong, expires_at_ms: jlong, spend_key: JByteArray<'_>, rho: JByteArray<'_>, diversifier: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "recipient request preparation", |env| {
        let chain_discriminant = u16::try_from(chain_discriminant)
            .map_err(|_| "chainDiscriminant must fit in u16".to_owned())?;
        let chain_id = java_kagemusha_text(env, &chain_id, "chainId")?
            .parse::<ChainId>()
            .map_err(|error| format!("chainId must be canonical: {error}"))?;
        let asset = parse_asset_definition(java_kagemusha_text(env, &asset, "asset")?)
            .map_err(|_| "asset must be a canonical asset-definition address".to_owned())?;
        let amount = java_kagemusha_amount(env, &atomic_units, scale)?;
        let recipient = parse_account_id_for_chain(
            java_kagemusha_text(env, &recipient, "recipient")?,
            chain_discriminant,
        )
        .map_err(|_| "recipient must be a canonical account address".to_owned())?;
        let receiver_device_id = java_kagemusha_text(env, &receiver_device_id, "receiverDeviceId")?;
        let receiver_public_key_bytes =
            read_java_byte_array(env, &receiver_public_key, "receiverPublicKey")
                .ok_or_else(|| "receiverPublicKey must be bytes".to_owned())?;
        let receiver_public_key =
            offline::KagemushaDevicePublicKeyV2::from_sec1_bytes(
                &receiver_public_key_bytes,
            )
            .map_err(|_| "receiverPublicKey must be an uncompressed P-256 point".to_owned())?;
        let request_id = java_kagemusha_fixed32(env, &request_id, "requestId")?;
        let issued_at_ms = java_positive_u64(
            issued_at_ms,
            "issuedAtMilliseconds must be positive",
        )?;
        let expires_at_ms = u64::try_from(expires_at_ms)
            .ok()
            .filter(|value| *value > issued_at_ms)
            .ok_or_else(|| "expiresAtMilliseconds must follow issuance".to_owned())?;
        let mut opening = java_kagemusha_note_opening_v2(env, &spend_key, &rho, &diversifier)?;
        let derivation_request =
            offline::KagemushaRecipientOutputDerivationRequestV2 {
                chain_id: chain_id.clone(),
                asset: asset.clone(),
                amount,
                request_id,
            };
        derivation_request
            .validate()
            .map_err(|_| "recipient output derivation fields are invalid".to_owned())?;
        let derivation_archive = norito::to_bytes(&derivation_request)
            .map_err(|error| format!("failed to encode derivation request: {error}"))?;
        let opening_archive = Zeroizing::new(
            norito::to_bytes(&opening)
                .map_err(|error| format!("failed to encode note opening: {error}"))?,
        );
        let derivation =
            kagemusha_recipient_output_derive_v2(&derivation_archive, opening_archive.as_slice())
                .map_err(|_| "recipient output derivation failed".to_owned())?;
        let recipient_key_reference =
            offline::kagemusha_receiver_key_reference_v2(&receiver_public_key)
                .map_err(|_| "receiver key reference derivation failed".to_owned())?;
        let payload = KagemushaRecipientPaymentRequestSigningPayloadV2 {
            chain_id,
            asset,
            amount,
            recipient,
            recipient_key_reference,
            receiver_device_id,
            receiver_public_key,
            request_id,
            issued_at_ms,
            expires_at_ms,
            recipient_output: derivation.recipient_output.clone(),
            sender_output_prover_material: derivation.sender_output_prover_material,
        };
        payload
            .validate_public_binding()
            .map_err(|_| "recipient request payload is invalid".to_owned())?;
        let payload_archive = norito::to_bytes(&payload)
            .map_err(|error| format!("failed to encode recipient payload: {error}"))?;
        let signing_bytes = payload
            .signing_bytes()
            .map_err(|_| "failed to derive recipient signing bytes".to_owned())?;
        let local_opening = opening_archive.to_vec();
        opening.zeroize();
        let mut fields = [
            payload_archive,
            signing_bytes,
            local_opening,
            derivation.recipient_output.note_commitment.to_vec(),
            derivation.recipient_output.spend_nullifier.to_vec(),
        ];
        java_kagemusha_secret_byte_arrays(env, &mut fields)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeCreateRecipientRequestV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeCreateRecipientRequestV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, payload: JByteArray<'_>, signature: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "recipient request signing", |env| {
        let payload = read_java_byte_array(env, &payload, "payload")
            .ok_or_else(|| "payload must be bytes".to_owned())?;
        let signature = read_java_byte_array(env, &signature, "signature")
            .ok_or_else(|| "signature must be bytes".to_owned())?;
        let request = kagemusha_recipient_payment_request_create_v2(&payload, &signature)
            .map_err(|_| "signature or payload was rejected".to_owned())?;
        let archive = norito::to_bytes(&request)
            .map_err(|error| format!("failed to encode signed request: {error}"))?;
        java_byte_array_raw(env, &archive)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeVerifyRecipientRequestV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeVerifyRecipientRequestV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>, verified_at_ms: jlong,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "recipient request verification", |env| {
        let request = read_java_byte_array(env, &request, "request")
            .ok_or_else(|| "request must be bytes".to_owned())?;
        let verified_at_ms = java_positive_u64(
            verified_at_ms,
            "verifiedAtMilliseconds must be positive",
        )?;
        let digest = kagemusha_recipient_payment_request_verify_v2(&request, verified_at_ms)
            .map_err(|_| "request signature, expiry, or binding was rejected".to_owned())?;
        java_byte_array_raw(env, &digest)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeCreateRecipientLineageQueryV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeCreateRecipientLineageQueryV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, chain_id: JByteArray<'_>, chain_discriminant: jint, recipient: JByteArray<'_>, receiver_device_id: JByteArray<'_>, asset: JByteArray<'_>, trusted_checkpoint_height: jlong,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "recipient lineage query creation", |env| {
        let chain_discriminant = u16::try_from(chain_discriminant)
            .map_err(|_| "chainDiscriminant must fit in u16".to_owned())?;
        let chain_id = java_kagemusha_text(env, &chain_id, "chainId")?
            .parse::<ChainId>()
            .map_err(|error| format!("chainId must be canonical: {error}"))?;
        let recipient = parse_account_id_for_chain(
            java_kagemusha_text(env, &recipient, "recipient")?,
            chain_discriminant,
        )
        .map_err(|_| "recipient must be a canonical account address".to_owned())?;
        let receiver_device_id = java_kagemusha_text(env, &receiver_device_id, "receiverDeviceId")?;
        let asset = parse_asset_definition(java_kagemusha_text(env, &asset, "asset")?)
            .map_err(|_| "asset must be a canonical asset-definition address".to_owned())?;
        let trusted_checkpoint_height = java_positive_u64(
            trusted_checkpoint_height,
            "trustedCheckpointHeight must be positive",
        )?;
        let query = kagemusha_recipient_lineage_query_create_v2(
            chain_id,
            recipient,
            receiver_device_id,
            asset,
            trusted_checkpoint_height,
        )
        .map_err(|_| "selector or trusted checkpoint height was rejected".to_owned())?;
        java_byte_array_raw(env, &query)
    })
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeVerifyRecipientRegistrationLineageV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeVerifyRecipientRegistrationLineageV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>, lineage: JByteArray<'_>, verified_at_ms: jlong, trusted_checkpoint_height: jlong, trusted_checkpoint_context_id: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, String> {
        let request = read_java_byte_array_bounded(
            env,
            &request,
            "request",
            KAGEMUSHA_PEER_MAX_V2,
        )
        .ok_or_else(|| "request must be a bounded nonempty archive".to_owned())?;
        let lineage = read_java_byte_array_bounded(
            env,
            &lineage,
            "lineage",
            offline_api::OFFLINE_RECIPIENT_LINEAGE_MAX_RESPONSE_BYTES,
        )
        .ok_or_else(|| "lineage must be a bounded nonempty archive".to_owned())?;
        let verified_at_ms = java_positive_u64(
            verified_at_ms,
            "verifiedAtMilliseconds must be positive",
        )?;
        let trusted_checkpoint_height = java_positive_u64(
            trusted_checkpoint_height,
            "trustedCheckpointHeight must be positive",
        )?;
        let trusted_checkpoint_context_id = java_bounded_fixed32(
            env,
            &trusted_checkpoint_context_id,
            "trustedCheckpointContextId",
            "trustedCheckpointContextId must contain exactly 32 bytes",
            Some("trustedCheckpointContextId must be a non-zero Iroha hash"),
        )?;
        let verified = kagemusha_recipient_registration_lineage_verify_v2(
            &request,
            &lineage,
            verified_at_ms,
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )
        .map_err(|_| {
            "receiver lineage request, active-state proofs, policy, or finality chain was rejected"
                .to_owned()
        })?;
        java_byte_array_pair(
            env,
            &verified.lineage_archive,
            &verified.promoted_checkpoint,
        )
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeCreateRecipientReceiveOfferV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeCreateRecipientReceiveOfferV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>, lineage: JByteArray<'_>, publisher_checkpoint_envelope: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "recipient receive-offer creation", |env| {
        let request = read_java_byte_array_bounded(
            env,
            &request,
            "request",
            KAGEMUSHA_PEER_MAX_V2,
        )
        .ok_or_else(|| "request must be a bounded nonempty archive".to_owned())?;
        let lineage = read_java_byte_array_bounded(
            env,
            &lineage,
            "lineage",
            offline_api::OFFLINE_RECIPIENT_LINEAGE_MAX_RESPONSE_BYTES,
        )
        .ok_or_else(|| "lineage must be a bounded nonempty archive".to_owned())?;
        let publisher_checkpoint_envelope = read_java_byte_array_bounded(
            env,
            &publisher_checkpoint_envelope,
            "publisherCheckpointEnvelope",
            offline_api::OFFLINE_RECIPIENT_OFFER_MAX_PUBLISHER_ENVELOPE_BYTES,
        )
        .ok_or_else(|| {
            "publisherCheckpointEnvelope must be a bounded nonempty envelope".to_owned()
        })?;
        let offer = kagemusha_recipient_receive_offer_create_v2(
            &request,
            &lineage,
            &publisher_checkpoint_envelope,
        )
        .map_err(|_| {
            "request, lineage, publisher envelope, or direct-peer size was rejected".to_owned()
        })?;
        java_byte_array_raw(env, &offer)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectRecipientReceiveOfferV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectRecipientReceiveOfferV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, offer: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, String> {
        let offer = read_java_byte_array_bounded(
            env,
            &offer,
            "offer",
            offline_api::OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES,
        )
        .ok_or_else(|| "offer must be a bounded nonempty archive".to_owned())?;
        let projected = kagemusha_recipient_receive_offer_project_v2(&offer)
            .map_err(|_| "offer is non-canonical, mismatched, or lacks an envelope".to_owned())?;
        java_kagemusha_arrays(
            env,
            &[
                projected.request_archive,
                projected.lineage_archive,
                projected.publisher_checkpoint_envelope,
            ],
        )
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeVerifyRecipientReceiveOfferV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeVerifyRecipientReceiveOfferV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, offer: JByteArray<'_>, verified_at_ms: jlong, trusted_checkpoint_height: jlong, trusted_checkpoint_context_id: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, String> {
        let offer = read_java_byte_array_bounded(
            env,
            &offer,
            "offer",
            offline_api::OFFLINE_RECIPIENT_OFFER_MAX_PEER_BYTES,
        )
        .ok_or_else(|| "offer must be a bounded nonempty archive".to_owned())?;
        let verified_at_ms = java_positive_u64(
            verified_at_ms,
            "verifiedAtMilliseconds must be positive",
        )?;
        let trusted_checkpoint_height = java_positive_u64(
            trusted_checkpoint_height,
            "trustedCheckpointHeight must be positive",
        )?;
        let trusted_checkpoint_context_id = java_bounded_fixed32(
            env,
            &trusted_checkpoint_context_id,
            "trustedCheckpointContextId",
            "trustedCheckpointContextId must contain exactly 32 bytes",
            Some("trustedCheckpointContextId must be a non-zero Iroha hash"),
        )?;
        let (projected, verified) = kagemusha_recipient_receive_offer_verify_v2(
            &offer,
            verified_at_ms,
            trusted_checkpoint_height,
            trusted_checkpoint_context_id,
        )
        .map_err(|_| {
            "offer request, active-state proof, or finality suffix was rejected".to_owned()
        })?;
        java_kagemusha_arrays(
            env,
            &[
                projected.request_archive,
                verified.lineage_archive,
                projected.publisher_checkpoint_envelope,
                verified.promoted_checkpoint.to_vec(),
            ],
        )
    })();
    java_result_or_throw(env, result, throw_java_illegal_argument, std::ptr::null_mut())
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildOutputMembershipFrontierV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildOutputMembershipFrontierV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, leaf_index: jint, flattened_siblings: JByteArray<'_>, directions: JByteArray<'_>, root: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "V4 output frontier construction", |env| {
        let leaf_index =
            u32::try_from(leaf_index).map_err(|_| "leafIndex must be non-negative".to_owned())?;
        let flattened_siblings = Zeroizing::new(
            read_java_byte_array(env, &flattened_siblings, "flattenedSiblings")
                .ok_or_else(|| "flattenedSiblings must be bytes".to_owned())?,
        );
        if flattened_siblings.len()
            != confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2 * 32
        {
            return Err("flattenedSiblings has the wrong length".to_owned());
        }
        let directions = Zeroizing::new(
            read_java_byte_array(env, &directions, "directions")
                .ok_or_else(|| "directions must be bytes".to_owned())?,
        );
        if directions.len() != confidential_v2::CONFIDENTIAL_TREE_DEPTH_V2 {
            return Err("directions has the wrong length".to_owned());
        }
        let root = java_kagemusha_fixed32(env, &root, "root")?;
        let mut output = std::ptr::null_mut();
        let mut output_len = 0;
        let status = unsafe {
            connect_norito_kagemusha_output_membership_frontier_build_v4(
                leaf_index,
                flattened_siblings.as_ptr(),
                c_ulong::try_from(flattened_siblings.len())
                    .map_err(|_| "flattenedSiblings length exceeds native range")?,
                directions.as_ptr(),
                c_ulong::try_from(directions.len())
                    .map_err(|_| "directions length exceeds native range")?,
                root.as_ptr(),
                32,
                &mut output,
                &mut output_len,
            )
        };
        let archive = Zeroizing::new(java_kagemusha_copy_c_archive_v4(
            status,
            output,
            output_len,
            KAGEMUSHA_FRONTIER_MAX_V4,
            "V4 output frontier construction",
        )?);
        java_byte_array_raw(env, archive.as_slice())
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeDeriveOutputMembershipPathsV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeDeriveOutputMembershipPathsV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, frontier: JByteArray<'_>, recipient_commitment: JByteArray<'_>, change_commitment: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "V4 output membership derivation", |env| {
        let frontier = Zeroizing::new(
            read_java_byte_array_bounded(
                env,
                &frontier,
                "frontier",
                KAGEMUSHA_FRONTIER_MAX_V4,
            )
            .ok_or_else(|| "frontier must be canonical bytes".to_owned())?,
        );
        let recipient = Zeroizing::new(
            read_java_byte_array(env, &recipient_commitment, "recipientCommitment")
                .ok_or_else(|| "recipientCommitment must be bytes".to_owned())?,
        );
        let change = Zeroizing::new(
            read_java_byte_array(env, &change_commitment, "changeCommitment")
                .ok_or_else(|| "changeCommitment must be bytes".to_owned())?,
        );
        if (recipient.is_empty() && change.is_empty())
            || (!recipient.is_empty() && recipient.len() != 32)
            || (!change.is_empty() && change.len() != 32)
        {
            return Err(
                "recipientCommitment or changeCommitment must contain a non-zero digest".to_owned(),
            );
        }
        if recipient.iter().all(|byte| *byte == 0) && !recipient.is_empty()
            || change.iter().all(|byte| *byte == 0) && !change.is_empty()
        {
            return Err("output commitments must be non-zero".to_owned());
        }
        let recipient_pointer = if recipient.is_empty() {
            std::ptr::null()
        } else {
            recipient.as_ptr()
        };
        let change_pointer = if change.is_empty() {
            std::ptr::null()
        } else {
            change.as_ptr()
        };
        let mut output = std::ptr::null_mut();
        let mut output_len = 0;
        let status = unsafe {
            connect_norito_kagemusha_output_membership_paths_derive_v4(
                frontier.as_ptr(),
                c_ulong::try_from(frontier.len())
                    .map_err(|_| "frontier length exceeds native range")?,
                recipient_pointer,
                c_ulong::try_from(recipient.len())
                    .map_err(|_| "recipientCommitment length exceeds native range")?,
                change_pointer,
                c_ulong::try_from(change.len())
                    .map_err(|_| "changeCommitment length exceeds native range")?,
                &mut output,
                &mut output_len,
            )
        };
        let archive = Zeroizing::new(java_kagemusha_copy_c_archive_v4(
            status,
            output,
            output_len,
            KAGEMUSHA_PATHS_MAX_V4,
            "V4 output membership derivation",
        )?);
        let mut paths = decode_canonical_kagemusha_sensitive_archive::<KagemushaOutputMembershipPathsV4>(archive.as_slice())
        .map_err(|_| "native output membership archive is not canonical".to_owned())?;
        let mut fields = Vec::with_capacity(21);
        fields.push(archive.to_vec());
        fields.push(paths.initial_root.to_vec());
        fields.push(paths.final_root.to_vec());
        fields.extend(java_kagemusha_output_leaf_projection_fields_v4(
            paths.recipient.as_ref(),
        ));
        fields.extend(java_kagemusha_output_leaf_projection_fields_v4(
            paths.change.as_ref(),
        ));
        fields.extend(java_kagemusha_output_path_projection_fields_v4(
            paths.dummy_leaf_index,
            &paths.dummy_path,
        ));
        paths.zeroize();
        java_kagemusha_secret_byte_arrays(env, &mut fields)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeValidateSpendableBranchV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeValidateSpendableBranchV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, provenance: JByteArray<'_>, membership_witness: JByteArray<'_>, opening: JByteArray<'_>, block_height: jlong,] -> jbyteArray => {
    let env = &mut env;
    let _permit = match try_preacquire_kagemusha_heavy_proof_permit_v4() {
        Ok(permit) => permit,
        Err(_) => {
            throw_java_illegal_state(
                env,
                "Kagemusha V4 spendable branch validation is busy; retry after the active proof completes"
                    .to_owned(),
            );
            return std::ptr::null_mut();
        }
    };
    java_kagemusha_result(env, "V4 spendable branch validation", |env| {
        let block_height = java_positive_u64(block_height, "blockHeight must be positive")?;
        let bundle = Zeroizing::new(
            read_java_byte_array_bounded(
                env,
                &bundle,
                "bundle",
                KAGEMUSHA_PEER_MAX_V4,
            )
            .ok_or_else(|| "bundle must be canonical bytes".to_owned())?,
        );
        let provenance = Zeroizing::new(
            read_java_byte_array_bounded(
                env,
                &provenance,
                "provenance",
                KAGEMUSHA_PROVENANCE_MAX_V4,
            )
            .ok_or_else(|| "provenance must be canonical bytes".to_owned())?,
        );
        let membership_witness = Zeroizing::new(
            read_java_byte_array_bounded(
                env,
                &membership_witness,
                "membershipWitness",
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
            .ok_or_else(|| "membershipWitness must be canonical bytes".to_owned())?,
        );
        let opening = Zeroizing::new(
            read_java_byte_array_bounded(
                env,
                &opening,
                "opening",
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )
            .ok_or_else(|| "opening must be canonical bytes".to_owned())?,
        );
        let mut output = std::ptr::null_mut();
        let mut output_len = 0;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_branch_validate_v4(
                bundle.as_ptr(),
                c_ulong::try_from(bundle.len())
                    .map_err(|_| "bundle length exceeds native range")?,
                provenance.as_ptr(),
                c_ulong::try_from(provenance.len())
                    .map_err(|_| "provenance length exceeds native range")?,
                membership_witness.as_ptr(),
                c_ulong::try_from(membership_witness.len())
                    .map_err(|_| "membershipWitness length exceeds native range")?,
                opening.as_ptr(),
                c_ulong::try_from(opening.len())
                    .map_err(|_| "opening length exceeds native range")?,
                block_height,
                &mut output,
                &mut output_len,
            )
        };
        let archive = Zeroizing::new(java_kagemusha_copy_c_archive_v4(
            status,
            output,
            output_len,
            KAGEMUSHA_FRONTIER_MAX_V4,
            "V4 spendable branch validation",
        )?);
        java_byte_array_raw(env, archive.as_slice())
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildOutputMembershipPathsV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildOutputMembershipPathsV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, initial_root: JByteArray<'_>, final_root: JByteArray<'_>, recipient_fields: JObjectArray<'_>, change_fields: JObjectArray<'_>, dummy_fields: JObjectArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "V4 output membership construction", |env| {
        let initial_root = java_kagemusha_fixed32(env, &initial_root, "initialRoot")?;
        let final_root = java_kagemusha_fixed32(env, &final_root, "finalRoot")?;
        let recipient_fields =
            java_kagemusha_byte_array_vector(env, &recipient_fields, "recipientFields")?;
        let change_fields = java_kagemusha_byte_array_vector(env, &change_fields, "changeFields")?;
        let dummy_fields = java_kagemusha_byte_array_vector(env, &dummy_fields, "dummyFields")?;
        if dummy_fields.len() != 4 {
            return Err("dummyFields must contain exactly four fields".to_owned());
        }
        let recipient = java_kagemusha_output_leaf_fields_v4(&recipient_fields, "recipientFields")?;
        let change = java_kagemusha_output_leaf_fields_v4(&change_fields, "changeFields")?;
        let dummy_leaf_index =
            java_kagemusha_decimal_u32(&dummy_fields[0], "dummyFields.leafIndex")?;
        let dummy_path = java_kagemusha_output_path_v4(
            dummy_leaf_index,
            &dummy_fields[1],
            &dummy_fields[2],
            &dummy_fields[3],
            "dummyFields.path",
        )?;
        let operation = match (recipient.is_some(), change.is_some()) {
            (true, false) => KagemushaOutputMembershipOperationV4::Init,
            (true, true) => KagemushaOutputMembershipOperationV4::Split,
            (false, true) => KagemushaOutputMembershipOperationV4::RedemptionChange,
            (false, false) => {
                return Err("recipientFields or changeFields must be present".to_owned());
            }
        };
        let mut paths = KagemushaOutputMembershipPathsV4 {
            initial_root,
            final_root,
            recipient,
            change,
            dummy_leaf_index,
            dummy_path,
        };
        paths
            .validate_shape(operation)
            .map_err(|_| "V4 output membership fields are invalid".to_owned())?;
        let archive_result = norito::to_bytes(&paths)
            .map_err(|error| format!("failed to encode V4 output membership: {error}"));
        paths.zeroize();
        let archive = Zeroizing::new(archive_result?);
        java_byte_array_raw(env, archive.as_slice())
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildInitRequestV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildInitRequestV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, anchor: JByteArray<'_>, proof: JByteArray<'_>, roster: JByteArray<'_>, opening: JByteArray<'_>, output_membership: JByteArray<'_>,] -> jbyteArray => {
    java_native_kagemusha_build_init_request_v4(
        &mut env,
        anchor,
        proof,
        roster,
        opening,
        output_membership,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildTopUpProvenanceV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildTopUpProvenanceV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, roster: JByteArray<'_>, anchors: JObjectArray<'_>, finality_proofs: JObjectArray<'_>, block_height: jlong,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "V4 top-up provenance construction", |env| {
        let bundle = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendBundleV4>(
            env,
            &bundle,
            "bundle",
            KAGEMUSHA_PEER_MAX_V4,
        )?;
        let roster = java_kagemusha_decode_archive_bounded::<KagemushaTopUpFinalityRosterArtifactV2>(
            env,
            &roster,
            "topUpFinalityRosterArtifact",
            KAGEMUSHA_ROSTER_MAX_V2
                as usize,
        )?;
        let anchor_archives = java_kagemusha_bounded_arrays(
            env,
            &anchors,
            "topUpAnchors",
            KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2,
            KAGEMUSHA_ANCHOR_MAX_V2 as usize,
        )?;
        let proof_archives = java_kagemusha_bounded_arrays(
            env,
            &finality_proofs,
            "topUpFinalityProofs",
            KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2,
            KAGEMUSHA_FINALITY_PROOF_MAX_V2 as usize,
        )?;
        if anchor_archives.is_empty()
            || anchor_archives.len()
                > KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2
            || proof_archives.len() != anchor_archives.len()
        {
            return Err(
                "topUpAnchors and topUpFinalityProofs must have the same 1..2 count".to_owned(),
            );
        }
        let mut evidence = Vec::with_capacity(anchor_archives.len());
        for index in 0..anchor_archives.len() {
            if anchor_archives[index].is_empty()
                || anchor_archives[index].len()
                    > KAGEMUSHA_ANCHOR_MAX_V2
                        as usize
            {
                return Err(format!("topUpAnchors[{index}] exceeds the V4 anchor limit"));
            }
            if proof_archives[index].is_empty()
                || proof_archives[index].len()
                    > KAGEMUSHA_FINALITY_PROOF_MAX_V2
                        as usize
            {
                return Err(format!(
                    "topUpFinalityProofs[{index}] exceeds the V4 finality-proof limit"
                ));
            }
            let topup_anchor = decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendTopUpAnchorV4>(&anchor_archives[index])
            .map_err(|_| format!("topUpAnchors[{index}] is not a canonical V4 archive"))?;
            let topup_finality_proof = decode_canonical_kagemusha_archive::<KagemushaTopUpFinalityProofV2>(&proof_archives[index])
            .map_err(|_| format!("topUpFinalityProofs[{index}] is not a canonical V4 archive"))?;
            evidence.push(
                KagemushaRecursiveSpendTopUpFinalityEvidenceV4 {
                    topup_anchor,
                    topup_finality_proof,
                },
            );
        }
        let block_height = java_positive_u64(block_height, "blockHeight must be positive")?;
        let provenance = KagemushaRecursiveSpendTopUpProvenanceV4 {
            topup_finality_roster_artifact: roster,
            topup_finality_evidence: evidence,
        };
        validate_kagemusha_topup_provenance_for_bundle_v4(&bundle, &provenance, block_height)
            .map_err(|_| {
                "V4 top-up provenance does not match the bundle or installed release".to_owned()
            })?;
        let archive = norito::to_bytes(&provenance)
            .map_err(|error| format!("failed to encode V4 top-up provenance: {error}"))?;
        if kagemusha_archive_out_of_bounds_for(
            archive.len(),
            KAGEMUSHA_PROVENANCE_MAX_V4,
        ) {
            return Err("encoded V4 top-up provenance exceeds its archive limit".to_owned());
        }
        java_byte_array_raw(env, &archive)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeValidateTopUpProvenanceV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeValidateTopUpProvenanceV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, provenance: JByteArray<'_>, block_height: jlong,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "V4 top-up provenance validation", |env| {
        let bundle = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendBundleV4>(
            env,
            &bundle,
            "bundle",
            KAGEMUSHA_PEER_MAX_V4,
        )?;
        let provenance = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendTopUpProvenanceV4>(
            env,
            &provenance,
            "topUpProvenance",
            KAGEMUSHA_PROVENANCE_MAX_V4,
        )?;
        let block_height = java_positive_u64(block_height, "blockHeight must be positive")?;
        validate_kagemusha_topup_provenance_for_bundle_v4(&bundle, &provenance, block_height)
            .map_err(|_| {
                "V4 top-up provenance does not match the bundle or installed release".to_owned()
            })?;
        let archive = norito::to_bytes(&provenance)
            .map_err(|error| format!("failed to encode V4 top-up provenance: {error}"))?;
        java_byte_array_raw(env, &archive)
    })
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildAppendRequestV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildAppendRequestV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundles: JObjectArray<'_>, topup_provenances: JObjectArray<'_>, openings: JObjectArray<'_>, witnesses: JObjectArray<'_>, change_opening: JByteArray<'_>, output_membership: JByteArray<'_>, verifier_commitment: JByteArray<'_>, operation_id: JByteArray<'_>, block_height: jlong,] -> jbyteArray => {
    java_native_kagemusha_build_append_request_v4(
        &mut env,
        bundles,
        topup_provenances,
        openings,
        witnesses,
        change_opening,
        output_membership,
        verifier_commitment,
        operation_id,
        block_height,
    )
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildVerifyRequestV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildVerifyRequestV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, recipient_request: JByteArray<'_>, topup_provenance: JByteArray<'_>, maximum_hops: jint, block_height: jlong, verified_at_ms: jlong,] -> jbyteArray => {
    java_native_kagemusha_build_verify_request_v4(
        &mut env,
        bundle,
        recipient_request,
        topup_provenance,
        maximum_hops,
        block_height,
        verified_at_ms,
        JavaKagemushaArtifactRegistryV4::Production,
    )
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildRedeemRequestV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildRedeemRequestV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, topup_provenance: JByteArray<'_>, opening: JByteArray<'_>, membership_witness: JByteArray<'_>, recipient: JByteArray<'_>, chain_discriminant: jint, atomic_units: JByteArray<'_>, scale: jint, change_opening: JByteArray<'_>, change_output_membership: JByteArray<'_>, verifier_commitment: JByteArray<'_>, operation_id: JByteArray<'_>, block_height: jlong,] -> jbyteArray => {
    java_native_kagemusha_build_redeem_request_v4(
        &mut env,
        bundle,
        topup_provenance,
        opening,
        membership_witness,
        recipient,
        chain_discriminant,
        atomic_units,
        scale,
        change_opening,
        change_output_membership,
        verifier_commitment,
        operation_id,
        block_height,
    )
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectPeerPaymentV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectPeerPaymentV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, payment: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "peer payment projection", |env| {
        let payment = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendPeerPaymentV4>(
            env,
            &payment,
            "payment",
            KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V4,
        )?;
        payment
            .validate_public_binding()
            .map_err(|_| "peer payment binding is invalid".to_owned())?;
        let operation_id = payment
            .operation_id()
            .map_err(|_| "peer payment operation id is invalid".to_owned())?;
        let recipient_request_digest = payment
            .recipient_request_digest()
            .map_err(|_| "peer payment request digest is invalid".to_owned())?;
        let topup_provenance = norito::to_bytes(&payment.topup_provenance)
            .map_err(|error| format!("failed to encode peer top-up provenance: {error}"))?;
        let mut fields = vec![
            java_kagemusha_projection_version_v1(),
            operation_id.to_vec(),
            recipient_request_digest.to_vec(),
            topup_provenance,
        ];
        java_kagemusha_append_branch_projection_v1(
            &mut fields,
            &payment.recipient_bundle,
            &payment.recipient_membership_witness,
        )?;
        java_kagemusha_arrays(env, &fields)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectInitResultV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectInitResultV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, result: JByteArray<'_>,] -> jobjectArray => {
    java_native_kagemusha_project_init_result_v4(&mut env, result)
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectSplitResultV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectSplitResultV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, result: JByteArray<'_>,] -> jobjectArray => {
    java_native_kagemusha_project_split_result_v4(&mut env, result)
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectVerifyResultV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectVerifyResultV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, result: JByteArray<'_>,] -> jobjectArray => {
    java_native_kagemusha_project_verify_result_v4(&mut env, result)
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectRedeemBuildResultV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectRedeemBuildResultV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, result: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "redeem build projection", |env| {
        let result = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendRedeemBuildResultV4>(
            env,
            &result,
            "redeemBuildResult",
            KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4,
        )?;
        result
            .validate_public_binding()
            .map_err(|_| "redeem build result binding is invalid".to_owned())?;
        let unsigned = norito::to_bytes(&result.unsigned)
            .map_err(|error| format!("failed to encode unsigned redemption: {error}"))?;
        let mut fields = vec![
            java_kagemusha_projection_version_v1(),
            unsigned,
            result.authorization_digest.to_vec(),
            result.operation_id.to_vec(),
        ];
        let change_present = validate_kagemusha_optional_branch_presence_v2(
            result.offline_change_bundle.is_some(),
            result.offline_change_membership_witness.is_some(),
        )
        .map_err(|_| "redeem build result has incomplete change material".to_owned())?;
        fields.push(vec![u8::from(change_present)]);
        if let (Some(bundle), Some(witness)) = (
            &result.offline_change_bundle,
            &result.offline_change_membership_witness,
        ) {
            fields.push(
                norito::to_bytes(result.offline_change_topup_provenance.as_ref().ok_or_else(
                    || "redeem build result is missing change provenance".to_owned(),
                )?)
                .map_err(|error| {
                    format!("failed to encode redemption change top-up provenance: {error}")
                })?,
            );
            java_kagemusha_append_branch_projection_v1(&mut fields, bundle, witness)?;
        }
        java_kagemusha_arrays(env, &fields)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePrepareAcknowledgementV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePrepareAcknowledgementV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>, payment: JByteArray<'_>, accepted_at_ms: jlong,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "acknowledgement preparation", |env| {
        let (request, payment) =
            java_kagemusha_acknowledgement_context_v2(env, &request, &payment)?;
        let accepted_at_ms = java_positive_u64(
            accepted_at_ms,
            "acceptedAtMilliseconds must be positive",
        )?;
        let payload =
            kagemusha_receiver_acknowledgement_payload_v2(&request, &payment, accepted_at_ms)
                .map_err(|_| "request/payment acknowledgement binding failed".to_owned())?;
        let payload_archive = norito::to_bytes(&payload)
            .map_err(|error| format!("failed to encode acknowledgement payload: {error}"))?;
        let signing_bytes = payload
            .signing_bytes()
            .map_err(|_| "failed to derive acknowledgement signing bytes".to_owned())?;
        java_kagemusha_arrays(
            env,
            &[
                payload_archive,
                signing_bytes,
                payload.operation_id.to_vec(),
                payload.recipient_request_digest.to_vec(),
                payload.payment_bundle_digest.to_vec(),
                payload.recipient_commitment.to_vec(),
            ],
        )
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeCreateAcknowledgementV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeCreateAcknowledgementV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, payload: JByteArray<'_>, signature: JByteArray<'_>, request: JByteArray<'_>, payment: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "acknowledgement signing", |env| {
        let payload = java_kagemusha_decode_archive::<KagemushaReceiverAcknowledgementPayloadV2>(env, &payload, "acknowledgementPayload")?;
        let signature = read_java_byte_array(env, &signature, "signature")
            .ok_or_else(|| "signature must be bytes".to_owned())?;
        let (request, payment) =
            java_kagemusha_acknowledgement_context_v2(env, &request, &payment)?;
        let acknowledgement = KagemushaReceiverAcknowledgementV2 {
            payload,
            signature: KagemushaDeviceSignatureV2::from_raw_bytes(
                &signature,
            )
            .map_err(|_| "signature is malformed".to_owned())?,
        };
        let archive = acknowledgement
            .canonical_archive_for_payment_v4(&request, &payment.recipient_bundle)
            .map_err(|_| "acknowledgement signature or payment binding failed".to_owned())?;
        java_byte_array_raw(env, &archive)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeVerifyAcknowledgementV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeVerifyAcknowledgementV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, acknowledgement: JByteArray<'_>, request: JByteArray<'_>, payment: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "acknowledgement verification", |env| {
        let acknowledgement = java_kagemusha_decode_archive::<KagemushaReceiverAcknowledgementV2>(env, &acknowledgement, "acknowledgement")?;
        let (request, payment) =
            java_kagemusha_acknowledgement_context_v2(env, &request, &payment)?;
        let result = acknowledgement
            .verified_result_v4(&request, &payment.recipient_bundle)
            .map_err(|_| "acknowledgement signature or binding failed".to_owned())?;
        result
            .validate_public_binding()
            .map_err(|_| "acknowledgement result binding failed".to_owned())?;
        java_kagemusha_arrays(
            env,
            &[
                vec![u8::from(result.valid)],
                result.operation_id.to_vec(),
                result.recipient_request_digest.to_vec(),
                result.payment_bundle_digest.to_vec(),
                result.acknowledgement_digest.to_vec(),
            ],
        )
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectReadinessV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectReadinessV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, readiness: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let archive = readiness;
    java_kagemusha_result(env, "readiness projection", |env| {
        let readiness = java_kagemusha_decode_archive::<offline_api::OfflineReadiness>(env, &archive, "readiness")?;
        let fields = java_kagemusha_project_readiness_v4_fields(readiness)?;
        java_kagemusha_arrays(env, &fields)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectAuthenticatedArtifactSetV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectAuthenticatedArtifactSetV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, artifact_set: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let archive = artifact_set;
    java_kagemusha_result(env, "authenticated artifact-set projection", |env| {
        let artifact_set = java_kagemusha_decode_archive::<offline_api::OfflineAuthenticatedArtifactSet>(env, &archive, "artifactSet")?;
        let fields = java_kagemusha_authenticated_artifact_set_v4_fields(&artifact_set)?;
        java_kagemusha_arrays(env, &fields)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectActiveVerifierV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectActiveVerifierV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, verifier: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let archive = verifier;
    java_kagemusha_result(env, "active verifier projection", |env| {
        let verifier = java_kagemusha_decode_archive::<offline_api::OfflineActiveTransferVerifier>(env, &archive, "activeVerifier")?;
        // Window membership is checked by projectReadiness; this projection still rejects a
        // structurally impossible window when used by future internal callers.
        if verifier
            .withdrawal_height
            .is_some_and(|withdrawal| withdrawal <= verifier.activation_height)
        {
            return Err("active verifier has an invalid activation window".to_owned());
        }
        let commitment = java_kagemusha_lower_hex_32(&verifier.commitment, "commitment")?;
        let schema = java_kagemusha_lower_hex_32(
            &verifier.public_inputs_schema_hash,
            "publicInputsSchemaHash",
        )?;
        java_kagemusha_arrays(
            env,
            &[
                verifier.id.backend.into_bytes(),
                verifier.id.name.into_bytes(),
                verifier.version.to_string().into_bytes(),
                verifier.circuit_id.into_bytes(),
                commitment,
                schema,
                verifier.max_proof_bytes.to_string().into_bytes(),
                verifier.activation_height.to_string().into_bytes(),
                verifier
                    .withdrawal_height
                    .map(|height| height.to_string().into_bytes())
                    .unwrap_or_default(),
            ],
        )
    })
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePrepareAuthorizationV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePrepareAuthorizationV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, authority: JByteArray<'_>, chain_discriminant: jint, device_id: JByteArray<'_>, asset_definition_id: JByteArray<'_>, operation_id: JByteArray<'_>, issued_at_ms: jlong, expires_at_ms: jlong, nonce: JByteArray<'_>, payload_digest: JByteArray<'_>, registration_hash: JByteArray<'_>, hardware_assertion_platform: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "authorization preparation", |env| {
        let chain_discriminant = u16::try_from(chain_discriminant)
            .map_err(|_| "chainDiscriminant must fit in u16".to_owned())?;
        let authority = parse_account_id_for_chain(
            java_kagemusha_text(env, &authority, "authority")?,
            chain_discriminant,
        )
        .map_err(|_| "authority must be a canonical account address".to_owned())?;
        let device_id = java_kagemusha_text(env, &device_id, "deviceId")?;
        if device_id.len() > 128 {
            return Err("deviceId exceeds 128 bytes".to_owned());
        }
        let asset_definition_id = parse_asset_definition(java_kagemusha_text(
            env,
            &asset_definition_id,
            "assetDefinitionId",
        )?)
        .map_err(|_| "assetDefinitionId must be canonical".to_owned())?;
        let operation_id = java_kagemusha_fixed32(env, &operation_id, "operationId")?;
        let issued_at_ms = java_positive_u64(
            issued_at_ms,
            "issuedAtMilliseconds must be positive",
        )?;
        let expires_at_ms = u64::try_from(expires_at_ms)
            .ok()
            .filter(|value| {
                *value > issued_at_ms
                    && *value - issued_at_ms
                        <= offline::KAGEMUSHA_REQUEST_AUTHORIZATION_MAX_TTL_MS_V2
            })
            .ok_or_else(|| "expiresAtMilliseconds is outside the authorization TTL".to_owned())?;
        let nonce = java_kagemusha_fixed32(env, &nonce, "nonce")?;
        let payload_digest = java_kagemusha_fixed32(env, &payload_digest, "payloadDigest")?;
        let registration_hash =
            java_kagemusha_fixed32(env, &registration_hash, "registrationHash")?;
        let platform = java_kagemusha_text(
            env,
            &hardware_assertion_platform,
            "hardwareAssertionPlatform",
        )?;
        let platform = KagemushaRequestAuthorizationPlatformV2::parse(&platform)
            .map_err(|_| "hardwareAssertionPlatform is unsupported".to_owned())?;
        let preparation = KagemushaRequestAuthorizationPreparationV2 {
            version: KAGEMUSHA_REQUEST_AUTHORIZATION_PREPARATION_VERSION_V2,
            authority,
            device_id,
            asset_definition_id,
            operation_id,
            issued_at_ms,
            expires_at_ms,
            nonce,
            payload_digest,
            registration_hash,
            platform,
        };
        preparation
            .validate()
            .map_err(|_| "authorization preparation fields are invalid".to_owned())?;
        let signing_bytes = preparation
            .signing_bytes()
            .map_err(|_| "failed to derive authorization signing bytes".to_owned())?;
        let preparation_archive = norito::to_bytes(&preparation)
            .map_err(|error| format!("failed to encode authorization preparation: {error}"))?;
        java_kagemusha_arrays(
            env,
            &[
                preparation_archive,
                signing_bytes,
                operation_id.to_vec(),
                payload_digest.to_vec(),
                registration_hash.to_vec(),
            ],
        )
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeFinalizeHardwareAuthorizationV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeFinalizeHardwareAuthorizationV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, preparation: JByteArray<'_>, authenticator_data: JByteArray<'_>, signature_der: JByteArray<'_>,] -> jni::sys::jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "authorization signing", |env| {
        let preparation =
            java_kagemusha_decode_archive_bounded::<KagemushaRequestAuthorizationPreparationV2>(
                env,
                &preparation,
                "authorizationPreparation",
                KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
            )?;
        preparation
            .validate()
            .map_err(|_| "authorization preparation is invalid".to_owned())?;
        let authenticator_data =
            read_java_byte_array(env, &authenticator_data, "authenticatorData")
                .ok_or_else(|| "authenticatorData must be bytes".to_owned())?;
        if authenticator_data.len()
            > offline::KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_AUTH_DATA_MAX_BYTES_V1
        {
            return Err("authenticatorData exceeds the protocol bound".to_owned());
        }
        let signature_der = read_java_byte_array_bounded(env, &signature_der, "signatureDer", 72)
            .ok_or_else(|| "signatureDer must be strict DER bytes".to_owned())?;
        let signature = kagemusha_device_signature_from_strict_der_v2(&signature_der)
            .map_err(|_| "signatureDer is not strict P-256 DER".to_owned())?;
        let authorization = preparation
            .finalize(authenticator_data, signature)
            .map_err(|_| "authorization platform result or binding was rejected".to_owned())?;
        let archive = norito::to_bytes(&authorization)
            .map_err(|error| format!("failed to encode authorization: {error}"))?;
        java_kagemusha_arrays(env, &[archive, signature.as_raw_bytes().to_vec()])
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeFinalizeIosAppAttestAuthorizationV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeFinalizeIosAppAttestAuthorizationV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, preparation: JByteArray<'_>, assertion_object: JByteArray<'_>,] -> jni::sys::jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "App Attest authorization finalization", |env| {
        let preparation = read_java_byte_array_bounded(
            env,
            &preparation,
            "authorizationPreparation",
            KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
        )
        .ok_or_else(|| "authorizationPreparation must be bounded bytes".to_owned())?;
        let assertion_object = read_java_byte_array_bounded(
            env,
            &assertion_object,
            "assertionObject",
            KAGEMUSHA_IOS_APP_ATTEST_ASSERTION_OBJECT_MAX_BYTES_V1,
        )
        .ok_or_else(|| "assertionObject must be bounded bytes".to_owned())?;
        let (archive, signature_raw, authenticator_data) =
            kagemusha_finalize_ios_app_attest_authorization_archive_v2(
                &preparation,
                &assertion_object,
            )
            .map_err(|_| {
                "assertionObject is not an exact App Attest assertion for this preparation"
                    .to_owned()
            })?;
        java_kagemusha_arrays(env, &[archive, signature_raw, authenticator_data])
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeFinalizeTopUpV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeFinalizeTopUpV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, unsigned: JByteArray<'_>, authorization: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "top-up finalization", |env| {
        let unsigned = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendTopUpUnsignedV4>(
            env,
            &unsigned,
            "topUpUnsigned",
            KAGEMUSHA_TOPUP_MAX_V4,
        )?;
        let authorization = java_kagemusha_decode_archive_bounded::<KagemushaRequestAuthorizationV2>(
            env,
            &authorization,
            "authorization",
            KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
        )?;
        let request = unsigned
            .into_request(authorization)
            .map_err(|_| "authorization does not bind the top-up payload".to_owned())?;
        let archive = norito::to_bytes(&request)
            .map_err(|error| format!("failed to encode top-up request: {error}"))?;
        if archive.len() > KAGEMUSHA_TOPUP_MAX_V4 {
            return Err("top-up request exceeds the V4 archive limit".to_owned());
        }
        java_byte_array_raw(env, &archive)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeFinalizeRedeemV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeFinalizeRedeemV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, build_result: JByteArray<'_>, authorization: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "redeem finalization", |env| {
        let build_result = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendRedeemBuildResultV4>(
            env,
            &build_result,
            "redeemBuildResult",
            KAGEMUSHA_LIFECYCLE_RESULT_MAX_V4,
        )?;
        let authorization = java_kagemusha_decode_archive_bounded::<KagemushaRequestAuthorizationV2>(
            env,
            &authorization,
            "authorization",
            KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
        )?;
        let result = build_result
            .into_redeem_result(authorization)
            .map_err(|_| "authorization does not bind the redeem payload".to_owned())?;
        // Do not make wallet code unwrap an opaque result archive: project the canonical Torii
        // request and stable idempotency key directly.
        let request = decode_canonical_kagemusha_archive::<offline::KagemushaRecursiveSpendRedeemRequestV4>(&result.redeem_request_archive)
        .map_err(|_| "native redeem result contains a non-canonical request".to_owned())?;
        request
            .validate_public_binding()
            .map_err(|_| "finalized redeem request binding is invalid".to_owned())?;
        let request_archive = norito::to_bytes(&request)
            .map_err(|error| format!("failed to encode redeem request: {error}"))?;
        if request_archive.len()
            > offline::KAGEMUSHA_RECURSIVE_SPEND_REDEEM_REQUEST_MAX_BYTES_V4
        {
            return Err("redeem request exceeds the V4 archive limit".to_owned());
        }
        java_kagemusha_arrays(env, &[request_archive, result.operation_id.to_vec()])
    })
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePrepareTopUpV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePrepareTopUpV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, chain_id: JByteArray<'_>, chain_discriminant: jint, asset_definition: JByteArray<'_>, payer: JByteArray<'_>, atomic_units: JByteArray<'_>, scale: jint, operation_id: JByteArray<'_>, spend_key: JByteArray<'_>, rho: JByteArray<'_>, diversifier: JByteArray<'_>, leaf_index: jint, flattened_siblings: JByteArray<'_>, directions: JByteArray<'_>, root: JByteArray<'_>, shield_verifier_commitment: JByteArray<'_>, artifact_binding: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, JavaKagemushaLifecycleFailure> {
        let _permit = try_preacquire_kagemusha_heavy_proof_permit_v4()
            .map_err(|error| java_kagemusha_bridge_failure("top-up", error))?;
        let invalid = |message: String| JavaKagemushaLifecycleFailure::Invalid(message);
        let chain_id = java_kagemusha_text(env, &chain_id, "chainId")
            .map_err(invalid)?
            .parse::<ChainId>()
            .map_err(|error| invalid(format!("chainId must be canonical: {error}")))?;
        let (asset_definition, balance_scope) = parse_asset_definition_with_balance_scope(
            java_kagemusha_text(env, &asset_definition, "assetDefinitionId").map_err(invalid)?,
        )
        .map_err(|_| {
            JavaKagemushaLifecycleFailure::Invalid(
                "assetDefinitionId must be a canonical address with optional balance scope"
                    .to_owned(),
            )
        })?;
        let chain_discriminant = u16::try_from(chain_discriminant).map_err(|_| {
            JavaKagemushaLifecycleFailure::Invalid("chainDiscriminant must fit in u16".to_owned())
        })?;
        let payer = parse_account_id_for_chain(
            java_kagemusha_text(env, &payer, "payer").map_err(invalid)?,
            chain_discriminant,
        )
        .map_err(|_| {
            JavaKagemushaLifecycleFailure::Invalid(
                "payer must be a canonical account address".to_owned(),
            )
        })?;
        let asset = AssetId::with_scope(asset_definition, payer.clone(), balance_scope);
        let amount = java_kagemusha_amount(env, &atomic_units, scale).map_err(invalid)?;
        let operation_id =
            java_kagemusha_fixed32(env, &operation_id, "operationId").map_err(invalid)?;
        let mut opening =
            java_kagemusha_note_opening_v2(env, &spend_key, &rho, &diversifier).map_err(invalid)?;
        let opening_archive = Zeroizing::new(norito::to_bytes(&opening).map_err(|error| {
            JavaKagemushaLifecycleFailure::Invalid(format!(
                "failed to encode note opening: {error}"
            ))
        })?);
        let leaf_index = u32::try_from(leaf_index).map_err(|_| {
            JavaKagemushaLifecycleFailure::Invalid("leafIndex must be non-negative".to_owned())
        })?;
        let sibling_bytes = Zeroizing::new(
            read_java_byte_array(env, &flattened_siblings, "siblings").ok_or_else(|| {
                JavaKagemushaLifecycleFailure::Invalid("siblings must be bytes".to_owned())
            })?,
        );
        let tree_depth = offline::KAGEMUSHA_CONFIDENTIAL_TREE_DEPTH_V2;
        if sibling_bytes.len() != tree_depth * 32 {
            opening.zeroize();
            return Err(JavaKagemushaLifecycleFailure::Invalid(format!(
                "siblings must contain exactly {tree_depth} 32-byte nodes"
            )));
        }
        let siblings = Zeroizing::new(
            sibling_bytes
                .chunks_exact(32)
                .map(|chunk| <[u8; 32]>::try_from(chunk).expect("32-byte chunk"))
                .collect::<Vec<_>>(),
        );
        let directions = Zeroizing::new(
            read_java_byte_array(env, &directions, "directions").ok_or_else(|| {
                JavaKagemushaLifecycleFailure::Invalid("directions must be bytes".to_owned())
            })?,
        );
        let root = java_kagemusha_fixed32(env, &root, "root").map_err(invalid)?;
        let mut canonical_path = KagemushaConfidentialMerklePathV2 {
            siblings: siblings.to_vec(),
            directions: directions.to_vec(),
            root,
        };
        let path_validation = canonical_path
            .validate_for_leaf_index(leaf_index)
            .map_err(|_| {
                JavaKagemushaLifecycleFailure::Invalid(
                    "next-zero path shape, directions, or leaf index is invalid".to_owned(),
                )
            });
        canonical_path.siblings.zeroize();
        canonical_path.directions.zeroize();
        canonical_path.root.zeroize();
        path_validation?;
        let shield_verifier_commitment =
            java_kagemusha_fixed32(env, &shield_verifier_commitment, "shieldVerifierCommitment")
                .map_err(invalid)?;
        let artifact_binding = java_kagemusha_decode_archive::<KagemushaRecursiveSpendArtifactBindingV4>(env, &artifact_binding, "artifactBinding")
        .map_err(invalid)?;
        artifact_binding.validate().map_err(|_| {
            JavaKagemushaLifecycleFailure::Invalid("artifact binding is invalid".to_owned())
        })?;
        let mut request = KagemushaTopUpShieldBuildRequestV4 {
            version: KAGEMUSHA_RECURSIVE_SPEND_LOCAL_WITNESS_VERSION_V4,
            chain_id,
            asset,
            amount,
            payer,
            operation_id,
            opening,
            leaf_index,
            zero_path: KagemushaTopUpZeroPathV2 {
                siblings: siblings.to_vec(),
                directions: directions.to_vec(),
                root,
            },
            shield_verifier_id: VerifyingKeyId::new(
                iroha_core::zk::ZK_BACKEND_HALO2_IPA,
                offline::KAGEMUSHA_VERIFIER_ROLE_TOPUP_SHIELD_V2,
            ),
            shield_verifier_commitment,
            artifact_binding,
        };
        let request_archive = Zeroizing::new(norito::to_bytes(&request).map_err(|error| {
            JavaKagemushaLifecycleFailure::Invalid(format!(
                "failed to encode local top-up request: {error}"
            ))
        })?);
        request.zeroize();
        let unsigned = kagemusha_topup_shield_build_unsigned_from_archive_v4(&request_archive)
            .map_err(|error| java_kagemusha_bridge_failure("top-up", error))?;
        let payload_digest = unsigned.digest().map_err(|_| {
            JavaKagemushaLifecycleFailure::Invalid(
                "top-up unsigned payload digest failed".to_owned(),
            )
        })?;
        let unsigned_archive = norito::to_bytes(&unsigned).map_err(|error| {
            JavaKagemushaLifecycleFailure::Invalid(format!(
                "failed to encode unsigned top-up: {error}"
            ))
        })?;
        let mut fields = [
            unsigned_archive,
            payload_digest.to_vec(),
            opening_archive.to_vec(),
            unsigned.current_note.note_commitment.to_vec(),
            unsigned.current_note.spend_nullifier.to_vec(),
            unsigned.shield_evidence.initial_root.to_vec(),
            unsigned.shield_evidence.finalized_root.to_vec(),
            operation_id.to_vec(),
            amount.atomic_units.to_string().into_bytes(),
            amount.scale.to_string().into_bytes(),
            leaf_index.to_string().into_bytes(),
        ];
        java_kagemusha_secret_byte_arrays(env, &mut fields)
            .map_err(JavaKagemushaLifecycleFailure::Unavailable)
    })();
    match result {
        Ok(fields) => fields,
        Err(JavaKagemushaLifecycleFailure::Invalid(message)) => {
            throw_java_illegal_argument(env, message);
            std::ptr::null_mut()
        }
        Err(JavaKagemushaLifecycleFailure::Unavailable(message)) => {
            throw_java_illegal_state(env, message);
            std::ptr::null_mut()
        }
    }
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectOperationStatusV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectOperationStatusV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, status: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    let archive = status;
    java_kagemusha_result(env, "operation status projection", |env| {
        use offline_api::{
            OfflineOperationKind, OfflineOperationResult, OfflineOperationStatus,
        };
        let status = java_kagemusha_decode_archive::<OfflineOperationStatus>(
            env,
            &archive,
            "operationStatus",
        )?;
        let fields = match status {
            OfflineOperationStatus::Pending {
                operation_id,
                kind,
                transaction_hash,
                submitted_at_ms,
            } => vec![
                b"pending".to_vec(),
                match kind {
                    OfflineOperationKind::TopUp => b"top_up".to_vec(),
                    OfflineOperationKind::Redeem => b"redeem".to_vec(),
                },
                java_kagemusha_lower_hex_32(&operation_id, "operationId")?,
                java_kagemusha_lower_hex_32(&transaction_hash, "transactionHash")?,
                submitted_at_ms.to_string().into_bytes(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            OfflineOperationStatus::Applied {
                operation_id,
                result: OfflineOperationResult::TopUp(result),
            } => vec![
                b"applied".to_vec(),
                b"top_up".to_vec(),
                java_kagemusha_lower_hex_32(&operation_id, "operationId")?,
                java_kagemusha_lower_hex_32(&result.transaction_hash, "transactionHash")?,
                result.finalized_block_height.to_string().into_bytes(),
                result.server_time_ms.to_string().into_bytes(),
                norito::to_bytes(&result.anchor).map_err(|error| {
                    format!("failed to encode finalized top-up anchor: {error}")
                })?,
                norito::to_bytes(&result.finality_proof)
                    .map_err(|error| format!("failed to encode top-up finality proof: {error}"))?,
                Vec::new(),
                Vec::new(),
            ],
            OfflineOperationStatus::Applied {
                operation_id,
                result: OfflineOperationResult::Redeem(result),
            } => vec![
                b"applied".to_vec(),
                b"redeem".to_vec(),
                java_kagemusha_lower_hex_32(&operation_id, "operationId")?,
                java_kagemusha_lower_hex_32(&result.transaction_hash, "transactionHash")?,
                result.finalized_block_height.to_string().into_bytes(),
                result.server_time_ms.to_string().into_bytes(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            OfflineOperationStatus::Rejected {
                operation_id,
                kind,
                transaction_hash,
                error,
            } => {
                if error.code.is_empty()
                    || error.code.trim() != error.code
                    || error.code.chars().any(char::is_control)
                    || error.message.is_empty()
                    || error.message.trim() != error.message
                    || error.message.chars().any(char::is_control)
                {
                    return Err("rejected status contains a malformed error".to_owned());
                }
                vec![
                    b"rejected".to_vec(),
                    match kind {
                        OfflineOperationKind::TopUp => b"top_up".to_vec(),
                        OfflineOperationKind::Redeem => b"redeem".to_vec(),
                    },
                    java_kagemusha_lower_hex_32(&operation_id, "operationId")?,
                    java_kagemusha_lower_hex_32(&transaction_hash, "transactionHash")?,
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                    error.code.into_bytes(),
                    error.message.into_bytes(),
                ]
            }
        };
        java_kagemusha_arrays(env, &fields)
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBranchClaimsConflictV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBranchClaimsConflictV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, left: JByteArray<'_>, right: JByteArray<'_>,] -> jboolean => {
    let env = &mut env;
    java_kagemusha_result(env, "branch claim comparison", |env| {
        let left = java_kagemusha_decode_archive::<KagemushaRecursiveSpendBranchClaimV2>(env, &left, "leftBranchClaim")?;
        let right = java_kagemusha_decode_archive::<KagemushaRecursiveSpendBranchClaimV2>(env, &right, "rightBranchClaim")?;
        Ok(if kagemusha_branch_claims_conflict_v2(&left, &right)? {
            JNI_TRUE
        } else {
            JNI_FALSE
        })
    })
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePrepareRedemptionChangeV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePrepareRedemptionChangeV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, input_opening: JByteArray<'_>, atomic_units: JByteArray<'_>, scale: jint, operation_id: JByteArray<'_>, entropy: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "V4 redemption change preparation", |env| {
        let bundle = java_kagemusha_decode_archive_bounded::<KagemushaRecursiveSpendBundleV4>(
            env,
            &bundle,
            "bundle",
            KAGEMUSHA_PEER_MAX_V4,
        )?;
        let input_opening = JavaKagemushaSensitiveOpeningV2 {
            value: java_kagemusha_decode_sensitive_archive::<KagemushaNoteOpeningV2>(
                env,
                &input_opening,
                "inputOpening",
            )?,
        };
        let change_amount = java_kagemusha_amount(env, &atomic_units, scale)?;
        let operation_id = java_kagemusha_fixed32_sensitive(env, &operation_id, "operationId")?;
        let entropy = java_kagemusha_fixed32_sensitive(env, &entropy, "entropy")?;
        let preparation = prepare_kagemusha_redemption_change_opening_v4(
            &bundle,
            &input_opening.value,
            change_amount,
            &operation_id,
            &entropy,
        )
        .map_err(|_| {
            "redemption change must bind a valid input note, smaller positive amount, operation id, and fresh entropy"
                .to_owned()
        })?;
        java_kagemusha_change_preparation_fields_v4(
            env,
            &preparation.opening,
            &preparation.output,
            "redemption change",
        )
    })
}
}

jni_platform_dual_export! {
    #[allow(clippy::too_many_arguments)]
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePreparePeerSplitChangeV4(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePreparePeerSplitChangeV4()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundles: JObjectArray<'_>, input_openings: JObjectArray<'_>, recipient_request: JByteArray<'_>, atomic_units: JByteArray<'_>, scale: jint, operation_id: JByteArray<'_>, entropy: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "V4 peer-split change preparation", |env| {
        let maximum_inputs = KAGEMUSHA_RECURSIVE_SPEND_MAX_INPUTS_V2;
        let bundle_archives = java_kagemusha_bounded_arrays(
            env,
            &bundles,
            "bundles",
            maximum_inputs,
            KAGEMUSHA_PEER_MAX_V4,
        )?;
        let opening_archives = java_kagemusha_bounded_arrays(
            env,
            &input_openings,
            "inputOpenings",
            maximum_inputs,
            KAGEMUSHA_AUTH_ARCHIVE_MAX_V2,
        )?;
        if bundle_archives.is_empty() || bundle_archives.len() != opening_archives.len() {
            return Err("bundles and inputOpenings must have the same 1..2 count".to_owned());
        }
        let mut decoded_bundles = Vec::with_capacity(bundle_archives.len());
        let mut decoded_openings = Vec::with_capacity(opening_archives.len());
        for index in 0..bundle_archives.len() {
            decoded_bundles.push(
                decode_canonical_kagemusha_archive::<KagemushaRecursiveSpendBundleV4>(&bundle_archives[index])
                .map_err(|_| format!("bundles[{index}] is not canonical V4"))?,
            );
            decoded_openings.push(
                decode_canonical_kagemusha_sensitive_archive::<KagemushaNoteOpeningV2>(
                    &opening_archives[index],
                )
                .map_err(|_| format!("inputOpenings[{index}] is not canonical"))?,
            );
        }
        let recipient_request = java_kagemusha_decode_archive_bounded::<KagemushaRecipientPaymentRequestV2>(
            env,
            &recipient_request,
            "recipientRequest",
            KAGEMUSHA_PEER_MAX_V2,
        )?;
        let change_amount = java_kagemusha_amount(env, &atomic_units, scale)?;
        let operation_id = java_kagemusha_fixed32_sensitive(env, &operation_id, "operationId")?;
        let entropy = java_kagemusha_fixed32_sensitive(env, &entropy, "entropy")?;
        let preparation = prepare_kagemusha_peer_split_change_opening_v4(
            &decoded_bundles,
            &decoded_openings,
            &recipient_request,
            change_amount,
            &operation_id,
            &entropy,
        )
        .map_err(|_| {
            "peer-split change must bind distinct exact inputs, recipient request, conserved amounts, operation id, and fresh entropy"
                .to_owned()
        })?;
        java_kagemusha_change_preparation_fields_v4(
            env,
            &preparation.opening,
            &preparation.output,
            "peer-split change",
        )
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePrepareNoteOpeningV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePrepareNoteOpeningV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, spend_key: JByteArray<'_>, rho: JByteArray<'_>, diversifier: JByteArray<'_>,] -> jbyteArray => {
    let env = &mut env;
    java_kagemusha_result(env, "note opening preparation", |env| {
        let mut opening = java_kagemusha_note_opening_v2(env, &spend_key, &rho, &diversifier)?;
        let archive = Zeroizing::new(
            norito::to_bytes(&opening)
                .map_err(|error| format!("failed to encode note opening: {error}"))?,
        );
        opening.zeroize();
        java_byte_array_raw(env, archive.as_slice())
    })
}
}

jni_platform_dual_export! {
    [fn Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeProjectRecipientRequestV2(), fn Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeProjectRecipientRequestV2()]
    args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>,] -> jobjectArray => {
    let env = &mut env;
    java_kagemusha_result(env, "recipient request projection", |env| {
        let request = java_kagemusha_decode_archive_bounded::<KagemushaRecipientPaymentRequestV2>(
            env,
            &request,
            "recipientRequest",
            KAGEMUSHA_JNI_PEER_REQUEST_MAX_BYTES_V2,
        )?;
        request
            .validate_public_binding()
            .map_err(|_| "recipient request signature or binding is invalid".to_owned())?;
        let receiver_public_key = request.receiver_public_key.as_sec1_bytes();
        let digest = request
            .digest()
            .map_err(|_| "recipient request digest is invalid".to_owned())?;
        java_kagemusha_arrays(
            env,
            &[
                request.chain_id.as_str().as_bytes().to_vec(),
                request.asset.to_string().into_bytes(),
                request.amount.atomic_units.to_string().into_bytes(),
                request.amount.scale.to_string().into_bytes(),
                request.recipient.to_string().into_bytes(),
                request.receiver_device_id.into_bytes(),
                request.request_id.to_vec(),
                request.issued_at_ms.to_string().into_bytes(),
                request.expires_at_ms.to_string().into_bytes(),
                request.recipient_output.note_commitment.to_vec(),
                request.recipient_output.spend_nullifier.to_vec(),
                request.recipient_key_reference.to_vec(),
                receiver_public_key.to_vec(),
                digest.to_vec(),
            ],
        )
    })
}
}

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
fn ensure_min_array_length(
    env: &mut JNIEnv<'_>,
    array: &JLongArray<'_>,
    required: i32,
    context: &str,
) -> bool {
    match env.get_array_length(array) {
        Ok(len) if len >= required => true,
        Ok(len) => {
            throw_java_illegal_argument(
                env,
                format!("{context} expects an output array with length >= {required}, got {len}"),
            );
            false
        }
        Err(err) => {
            throw_java_illegal_argument(
                env,
                format!("{context} failed to read array length: {err}"),
            );
            false
        }
    }
}

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
fn read_long_array(
    env: &mut JNIEnv<'_>,
    array: &JLongArray<'_>,
    context: &str,
) -> Option<Vec<i64>> {
    let len = match env.get_array_length(array) {
        Ok(value) => value,
        Err(err) => {
            throw_java_illegal_argument(
                env,
                format!("{context} failed to read array length: {err}"),
            );
            return None;
        }
    } as usize;

    let mut buf = vec![0i64; len];
    if let Err(err) = env.get_long_array_region(array, 0, &mut buf) {
        throw_java_illegal_state(
            env,
            format!("{context} failed to read array contents: {err}"),
        );
        return None;
    }
    Some(buf)
}

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
fn write_long_array(
    env: &mut JNIEnv<'_>,
    array: &JLongArray<'_>,
    values: &[i64],
    context: &str,
) -> bool {
    if let Err(err) = env.set_long_array_region(array, 0, values) {
        throw_java_illegal_state(
            env,
            format!("{context} failed to write output array: {err}"),
        );
        return false;
    }
    true
}

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
fn convert_field_elem<L: Into<String>>(
    env: &mut JNIEnv<'_>,
    array: &JLongArray<'_>,
    context: L,
) -> Option<[u64; 4]> {
    let context = context.into();
    let buf = read_long_array(env, array, &context)?;
    if buf.len() != 4 {
        throw_java_illegal_argument(env, format!("{context} expects an array of length 4"));
        return None;
    }
    let mut limbs = [0u64; 4];
    for (dst, src) in limbs.iter_mut().zip(buf.iter()) {
        *dst = *src as u64;
    }
    Some(limbs)
}

#[cfg(any(
    target_os = "android",
    target_os = "linux",
    target_os = "macos",
    target_os = "windows"
))]
fn convert_field_elems<L: Into<String>>(
    env: &mut JNIEnv<'_>,
    array: &JLongArray<'_>,
    context: L,
) -> Option<Vec<[u64; 4]>> {
    let context = context.into();
    let buf = read_long_array(env, array, &context)?;
    if buf.len() % 4 != 0 {
        throw_java_illegal_argument(
            env,
            format!("{context} expects a flattened array with a length multiple of 4"),
        );
        return None;
    }
    let mut elems = Vec::with_capacity(buf.len() / 4);
    for chunk in buf.chunks_exact(4) {
        let mut limbs = [0u64; 4];
        for (dst, src) in limbs.iter_mut().zip(chunk.iter()) {
            *dst = *src as u64;
        }
        elems.push(limbs);
    }
    Some(elems)
}

type Bn254CudaBinary = fn([u64; 4], [u64; 4]) -> Option<[u64; 4]>;
type Bn254CudaBinaryBatch = fn(&[[u64; 4]], &[[u64; 4]]) -> Option<Vec<[u64; 4]>>;

fn java_bn254_cuda_binary(
    env: &mut JNIEnv<'_>,
    a: &JLongArray<'_>,
    b: &JLongArray<'_>,
    out: &JLongArray<'_>,
    label: &str,
    kernel: &str,
    operation: Bn254CudaBinary,
) -> jboolean {
    use jni::sys::{JNI_FALSE, JNI_TRUE};

    if !ensure_min_array_length(env, out, 4, label) {
        return JNI_FALSE;
    }
    let Some(a) = convert_field_elem(env, a, format!("{label} input a")) else {
        return JNI_FALSE;
    };
    let Some(b) = convert_field_elem(env, b, format!("{label} input b")) else {
        return JNI_FALSE;
    };
    let Some(result) = catch_unwind_to_java(env, kernel, || operation(a, b)) else {
        return JNI_FALSE;
    };
    let Some(field) = result else {
        return JNI_FALSE;
    };
    let values = field.map(|limb| limb as i64);
    if write_long_array(env, out, &values, label) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

fn java_bn254_cuda_binary_batch(
    env: &mut JNIEnv<'_>,
    lhs: &JLongArray<'_>,
    rhs: &JLongArray<'_>,
    out: &JLongArray<'_>,
    label: &str,
    kernel: &str,
    operation: Bn254CudaBinaryBatch,
) -> jboolean {
    use jni::sys::{JNI_FALSE, JNI_TRUE};

    let Some(lhs) = convert_field_elems(env, lhs, format!("{label} lhs")) else {
        return JNI_FALSE;
    };
    let Some(rhs) = convert_field_elems(env, rhs, format!("{label} rhs")) else {
        return JNI_FALSE;
    };
    if lhs.len() != rhs.len() {
        throw_java_illegal_argument(env, format!("{label} expects matching batch lengths"));
        return JNI_FALSE;
    }
    let out_len = match i32::try_from(lhs.len().saturating_mul(4)) {
        Ok(value) => value,
        Err(_) => {
            throw_java_illegal_argument(env, format!("{label} output exceeds Java array limits"));
            return JNI_FALSE;
        }
    };
    if !ensure_min_array_length(env, out, out_len, label) {
        return JNI_FALSE;
    }
    let Some(result) = catch_unwind_to_java(env, kernel, || operation(&lhs, &rhs)) else {
        return JNI_FALSE;
    };
    let Some(fields) = result else {
        return JNI_FALSE;
    };
    let values = fields
        .into_iter()
        .flatten()
        .map(|limb| limb as i64)
        .collect::<Vec<_>>();
    if write_long_array(env, out, &values, label) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativePoseidon2 args [mut env: JNIEnv<'_>, _class: JClass<'_>, a: jlong, b: jlong, out: JLongArray<'_>,] -> jboolean => {
    use jni::sys::{JNI_FALSE, JNI_TRUE};

    if !ensure_min_array_length(&mut env, &out, 1, "poseidon2") {
        return JNI_FALSE;
    }
    let result = match catch_unwind_to_java(&mut env, "poseidon2_cuda", || {
        ivm::poseidon2_cuda(a as u64, b as u64)
    }) {
        Some(value) => value,
        None => return JNI_FALSE,
    };
    if let Some(hash) = result {
        let value = [hash as i64];
        if write_long_array(&mut env, &out, &value, "poseidon2") {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    } else {
        JNI_FALSE
    }
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativePoseidon2Batch args [mut env: JNIEnv<'_>, _class: JClass<'_>, inputs: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    use jni::sys::{JNI_FALSE, JNI_TRUE};

    let buf = match read_long_array(&mut env, &inputs, "poseidon2Batch inputs") {
        Some(values) => values,
        None => return JNI_FALSE,
    };
    if buf.len() % 2 != 0 {
        throw_java_illegal_argument(
            &mut env,
            "poseidon2Batch inputs must contain an even number of elements".into(),
        );
        return JNI_FALSE;
    }
    let batch_size = (buf.len() / 2) as i32;
    if !ensure_min_array_length(&mut env, &out, batch_size, "poseidon2Batch") {
        return JNI_FALSE;
    }
    let mut tuples = Vec::with_capacity(batch_size as usize);
    for chunk in buf.chunks_exact(2) {
        tuples.push((chunk[0] as u64, chunk[1] as u64));
    }
    let result = match catch_unwind_to_java(&mut env, "poseidon2_cuda_many", || {
        ivm::poseidon2_cuda_many(&tuples)
    }) {
        Some(value) => value,
        None => return JNI_FALSE,
    };
    if let Some(outputs) = result {
        let values: Vec<i64> = outputs.into_iter().map(|value| value as i64).collect();
        if write_long_array(&mut env, &out, &values, "poseidon2Batch") {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    } else {
        JNI_FALSE
    }
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativePoseidon6 args [mut env: JNIEnv<'_>, _class: JClass<'_>, inputs: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    use jni::sys::{JNI_FALSE, JNI_TRUE};

    if !ensure_min_array_length(&mut env, &out, 1, "poseidon6") {
        return JNI_FALSE;
    }
    let buf = match read_long_array(&mut env, &inputs, "poseidon6 inputs") {
        Some(values) => values,
        None => return JNI_FALSE,
    };
    if buf.len() != 6 {
        throw_java_illegal_argument(&mut env, "poseidon6 expects six inputs".into());
        return JNI_FALSE;
    }
    let mut state = [0u64; 6];
    for (dst, src) in state.iter_mut().zip(buf.iter()) {
        *dst = *src as u64;
    }
    let result =
        match catch_unwind_to_java(&mut env, "poseidon6_cuda", || ivm::poseidon6_cuda(state)) {
            Some(value) => value,
            None => return JNI_FALSE,
        };
    if let Some(hash) = result {
        let value = [hash as i64];
        if write_long_array(&mut env, &out, &value, "poseidon6") {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    } else {
        JNI_FALSE
    }
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativePoseidon6Batch args [mut env: JNIEnv<'_>, _class: JClass<'_>, inputs: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    use jni::sys::{JNI_FALSE, JNI_TRUE};

    let buf = match read_long_array(&mut env, &inputs, "poseidon6Batch inputs") {
        Some(values) => values,
        None => return JNI_FALSE,
    };
    if buf.len() % 6 != 0 {
        throw_java_illegal_argument(
            &mut env,
            "poseidon6Batch inputs must be multiples of six".into(),
        );
        return JNI_FALSE;
    }
    let batch_size = (buf.len() / 6) as i32;
    if !ensure_min_array_length(&mut env, &out, batch_size, "poseidon6Batch") {
        return JNI_FALSE;
    }
    let mut states = Vec::with_capacity(batch_size as usize);
    for chunk in buf.chunks_exact(6) {
        let mut state = [0u64; 6];
        for (dst, src) in state.iter_mut().zip(chunk.iter()) {
            *dst = *src as u64;
        }
        states.push(state);
    }
    let result = match catch_unwind_to_java(&mut env, "poseidon6_cuda_many", || {
        ivm::poseidon6_cuda_many(&states)
    }) {
        Some(value) => value,
        None => return JNI_FALSE,
    };
    if let Some(outputs) = result {
        let values: Vec<i64> = outputs.into_iter().map(|value| value as i64).collect();
        if write_long_array(&mut env, &out, &values, "poseidon6Batch") {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    } else {
        JNI_FALSE
    }
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativeBn254Add args [mut env: JNIEnv<'_>, _class: JClass<'_>, a: JLongArray<'_>, b: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    java_bn254_cuda_binary(
        &mut env,
        &a,
        &b,
        &out,
        "bn254Add",
        "bn254_add_cuda",
        ivm::bn254_add_cuda,
    )
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativeBn254Sub args [mut env: JNIEnv<'_>, _class: JClass<'_>, a: JLongArray<'_>, b: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    java_bn254_cuda_binary(
        &mut env,
        &a,
        &b,
        &out,
        "bn254Sub",
        "bn254_sub_cuda",
        ivm::bn254_sub_cuda,
    )
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativeBn254Mul args [mut env: JNIEnv<'_>, _class: JClass<'_>, a: JLongArray<'_>, b: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    java_bn254_cuda_binary(
        &mut env,
        &a,
        &b,
        &out,
        "bn254Mul",
        "bn254_mul_cuda",
        ivm::bn254_mul_cuda,
    )
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativeBn254AddBatch args [mut env: JNIEnv<'_>, _class: JClass<'_>, lhs: JLongArray<'_>, rhs: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    java_bn254_cuda_binary_batch(
        &mut env,
        &lhs,
        &rhs,
        &out,
        "bn254AddBatch",
        "bn254_add_batch_cuda",
        ivm::bn254_add_batch_cuda,
    )
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativeBn254SubBatch args [mut env: JNIEnv<'_>, _class: JClass<'_>, lhs: JLongArray<'_>, rhs: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    java_bn254_cuda_binary_batch(
        &mut env,
        &lhs,
        &rhs,
        &out,
        "bn254SubBatch",
        "bn254_sub_batch_cuda",
        ivm::bn254_sub_batch_cuda,
    )
}
}

jni_platform_export! {
    Java_org_hyperledger_iroha_android_gpu_CudaAccelerators_nativeBn254MulBatch args [mut env: JNIEnv<'_>, _class: JClass<'_>, lhs: JLongArray<'_>, rhs: JLongArray<'_>, out: JLongArray<'_>,] -> jboolean => {
    java_bn254_cuda_binary_batch(
        &mut env,
        &lhs,
        &rhs,
        &out,
        "bn254MulBatch",
        "bn254_mul_batch_cuda",
        ivm::bn254_mul_batch_cuda,
    )
}
}

fn providers_from_json(value: &JsonValue) -> Result<Vec<LocalProviderInput>, c_int> {
    let arr = value.as_array().ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    let mut providers = Vec::with_capacity(arr.len());
    for entry in arr {
        let obj = entry.as_object().ok_or(ERR_FETCH_PROVIDERS_JSON)?;
        let name = obj
            .get("name")
            .and_then(JsonValue::as_str)
            .map(str::to_owned)
            .ok_or(ERR_FETCH_PROVIDERS_JSON)?;
        let path = obj
            .get("path")
            .and_then(JsonValue::as_str)
            .map(str::to_owned)
            .ok_or(ERR_FETCH_PROVIDERS_JSON)?;
        let max_concurrent = obj
            .get("max_concurrent")
            .and_then(JsonValue::as_u64)
            .map(|value| {
                let converted =
                    u32::try_from(value).map_err(|_| ERR_FETCH_INVALID_MAX_CONCURRENT)?;
                if converted == 0 {
                    Err(ERR_FETCH_INVALID_MAX_CONCURRENT)
                } else {
                    Ok(converted)
                }
            })
            .transpose()?;
        let weight = obj
            .get("weight")
            .and_then(JsonValue::as_u64)
            .map(|value| u32::try_from(value).map_err(|_| ERR_FETCH_INVALID_WEIGHT))
            .transpose()?;
        let metadata = obj
            .get("metadata")
            .map(|value| provider_metadata_from_json(value, &name))
            .transpose()?;
        providers.push(LocalProviderInput {
            name,
            path: PathBuf::from(path),
            max_concurrent,
            weight,
            metadata,
        });
    }
    Ok(providers)
}

fn provider_metadata_from_json(
    value: &JsonValue,
    alias: &str,
) -> Result<ProviderMetadataInput, c_int> {
    let obj = value.as_object().ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    let provider_id = Some(
        obj.get("provider_id")
            .and_then(JsonValue::as_str)
            .unwrap_or(alias)
            .to_owned(),
    );
    let profile_id = obj
        .get("profile_id")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let profile_aliases =
        if let Some(aliases) = obj.get("profile_aliases").and_then(JsonValue::as_array) {
            let mut list = Vec::with_capacity(aliases.len());
            for alias in aliases {
                list.push(alias.as_str().ok_or(ERR_FETCH_PROVIDERS_JSON)?.to_owned());
            }
            Some(list)
        } else {
            None
        };
    let availability = obj
        .get("availability")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let stake_amount = obj
        .get("stake_amount")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let max_streams = obj
        .get("max_streams")
        .and_then(JsonValue::as_u64)
        .map(|value| u32::try_from(value).map_err(|_| ERR_FETCH_PROVIDERS_JSON))
        .transpose()?;
    let refresh_deadline = obj.get("refresh_deadline").and_then(JsonValue::as_u64);
    let expires_at = obj.get("expires_at").and_then(JsonValue::as_u64);
    let ttl_secs = obj.get("ttl_secs").and_then(JsonValue::as_u64);
    let allow_unknown_capabilities = obj
        .get("allow_unknown_capabilities")
        .and_then(JsonValue::as_bool);
    let capability_names =
        if let Some(names) = obj.get("capability_names").and_then(JsonValue::as_array) {
            let mut list = Vec::with_capacity(names.len());
            for name in names {
                list.push(name.as_str().ok_or(ERR_FETCH_PROVIDERS_JSON)?.to_owned());
            }
            Some(list)
        } else {
            None
        };
    let rendezvous_topics =
        if let Some(topics) = obj.get("rendezvous_topics").and_then(JsonValue::as_array) {
            let mut list = Vec::with_capacity(topics.len());
            for topic in topics {
                list.push(topic.as_str().ok_or(ERR_FETCH_PROVIDERS_JSON)?.to_owned());
            }
            Some(list)
        } else {
            None
        };
    let notes = obj
        .get("notes")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let range_capability = obj
        .get("range_capability")
        .map(range_capability_from_json)
        .transpose()?;
    let stream_budget = obj
        .get("stream_budget")
        .map(stream_budget_from_json)
        .transpose()?;
    let transport_hints = obj
        .get("transport_hints")
        .map(transport_hints_from_json)
        .transpose()?;

    Ok(ProviderMetadataInput {
        provider_id,
        profile_id,
        profile_aliases,
        availability,
        stake_amount,
        max_streams,
        refresh_deadline,
        expires_at,
        ttl_secs,
        allow_unknown_capabilities,
        capability_names,
        rendezvous_topics,
        notes,
        range_capability,
        stream_budget,
        transport_hints,
    })
}

fn range_capability_from_json(value: &JsonValue) -> Result<RangeCapabilityInput, c_int> {
    let obj = value.as_object().ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    let max_chunk_span = obj
        .get("max_chunk_span")
        .and_then(JsonValue::as_u64)
        .ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    let min_granularity = obj
        .get("min_granularity")
        .and_then(JsonValue::as_u64)
        .ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    Ok(RangeCapabilityInput {
        max_chunk_span: u32::try_from(max_chunk_span).map_err(|_| ERR_FETCH_PROVIDERS_JSON)?,
        min_granularity: u32::try_from(min_granularity).map_err(|_| ERR_FETCH_PROVIDERS_JSON)?,
        supports_sparse_offsets: obj
            .get("supports_sparse_offsets")
            .and_then(JsonValue::as_bool),
        requires_alignment: obj.get("requires_alignment").and_then(JsonValue::as_bool),
        supports_merkle_proof: obj
            .get("supports_merkle_proof")
            .and_then(JsonValue::as_bool),
    })
}

fn stream_budget_from_json(value: &JsonValue) -> Result<StreamBudgetInput, c_int> {
    let obj = value.as_object().ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    let max_in_flight = obj
        .get("max_in_flight")
        .and_then(JsonValue::as_u64)
        .ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    let max_bytes_per_sec = obj
        .get("max_bytes_per_sec")
        .and_then(JsonValue::as_u64)
        .ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    let burst_bytes = obj.get("burst_bytes").and_then(JsonValue::as_u64);
    Ok(StreamBudgetInput {
        max_in_flight: u16::try_from(max_in_flight).map_err(|_| ERR_FETCH_PROVIDERS_JSON)?,
        max_bytes_per_sec,
        burst_bytes,
    })
}

fn transport_hints_from_json(value: &JsonValue) -> Result<Vec<TransportHintInput>, c_int> {
    let arr = value.as_array().ok_or(ERR_FETCH_PROVIDERS_JSON)?;
    let mut hints = Vec::with_capacity(arr.len());
    for entry in arr {
        let obj = entry.as_object().ok_or(ERR_FETCH_PROVIDERS_JSON)?;
        let protocol = obj
            .get("protocol")
            .and_then(JsonValue::as_str)
            .map(str::to_owned)
            .ok_or(ERR_FETCH_PROVIDERS_JSON)?;
        let protocol_id = obj
            .get("protocol_id")
            .and_then(JsonValue::as_u64)
            .map(|value| u8::try_from(value).map_err(|_| ERR_FETCH_PROVIDERS_JSON))
            .transpose()?
            .ok_or(ERR_FETCH_PROVIDERS_JSON)?;
        let priority = obj
            .get("priority")
            .map(|value| value.as_u64().ok_or(ERR_FETCH_PROVIDERS_JSON))
            .transpose()?
            .unwrap_or(0);
        hints.push(TransportHintInput {
            protocol,
            protocol_id,
            priority: u8::try_from(priority).map_err(|_| ERR_FETCH_PROVIDERS_JSON)?,
        });
    }
    Ok(hints)
}

fn telemetry_from_json(value: &JsonValue) -> Result<TelemetryEntryInput, c_int> {
    let obj = value.as_object().ok_or(ERR_FETCH_OPTIONS_JSON)?;
    let provider_id = obj
        .get("provider_id")
        .and_then(JsonValue::as_str)
        .map(str::to_owned)
        .ok_or(ERR_FETCH_OPTIONS_JSON)?;
    let reputation_score_bps = match obj.get("reputation_score_bps") {
        Some(value) => {
            let score = value.as_u64().ok_or(ERR_FETCH_OPTIONS_JSON)?;
            if score > 10_000 {
                return Err(ERR_FETCH_OPTIONS_JSON);
            }
            Some(u16::try_from(score).map_err(|_| ERR_FETCH_OPTIONS_JSON)?)
        }
        None => None,
    };
    Ok(TelemetryEntryInput {
        provider_id,
        qos_score: obj.get("qos_score").and_then(JsonValue::as_f64),
        latency_p95_ms: obj.get("latency_p95_ms").and_then(JsonValue::as_f64),
        failure_rate_ewma: obj.get("failure_rate_ewma").and_then(JsonValue::as_f64),
        token_health: obj.get("token_health").and_then(JsonValue::as_f64),
        staking_weight: obj.get("staking_weight").and_then(JsonValue::as_f64),
        reputation_score_bps,
        penalty: obj.get("penalty").and_then(JsonValue::as_bool),
        last_updated_unix: obj.get("last_updated_unix").and_then(JsonValue::as_u64),
    })
}

fn options_from_json(value: &JsonValue) -> Result<LocalFetchOptions, c_int> {
    let obj = value.as_object().ok_or(ERR_FETCH_OPTIONS_JSON)?;
    let verify_digests = obj.get("verify_digests").and_then(JsonValue::as_bool);
    let verify_lengths = obj.get("verify_lengths").and_then(JsonValue::as_bool);
    let retry_budget = obj
        .get("retry_budget")
        .and_then(JsonValue::as_u64)
        .map(|value| u32::try_from(value).map_err(|_| ERR_FETCH_OPTIONS_JSON))
        .transpose()?;
    let provider_failure_threshold = obj
        .get("provider_failure_threshold")
        .and_then(JsonValue::as_u64)
        .map(|value| u32::try_from(value).map_err(|_| ERR_FETCH_OPTIONS_JSON))
        .transpose()?;
    let max_parallel = obj
        .get("max_parallel")
        .and_then(JsonValue::as_u64)
        .map(|value| u32::try_from(value).map_err(|_| ERR_FETCH_OPTIONS_JSON))
        .transpose()?;
    let max_peers = obj
        .get("max_peers")
        .and_then(JsonValue::as_u64)
        .map(|value| u32::try_from(value).map_err(|_| ERR_FETCH_OPTIONS_JSON))
        .transpose()?;
    let chunker_handle = obj
        .get("chunker_handle")
        .and_then(JsonValue::as_str)
        .map(str::to_owned);
    let telemetry_region = obj
        .get("telemetry_region")
        .and_then(JsonValue::as_str)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let telemetry = if let Some(telemetry) = obj.get("telemetry").and_then(JsonValue::as_array) {
        let mut entries = Vec::with_capacity(telemetry.len());
        for entry in telemetry {
            entries.push(telemetry_from_json(entry)?);
        }
        entries
    } else {
        Vec::new()
    };
    let use_scoreboard = obj.get("use_scoreboard").and_then(JsonValue::as_bool);
    let scoreboard_now_unix_secs = obj
        .get("scoreboard_now_unix_secs")
        .and_then(JsonValue::as_u64);
    let deny_providers = if let Some(deny) = obj.get("deny_providers").and_then(JsonValue::as_array)
    {
        let mut list = Vec::with_capacity(deny.len());
        for entry in deny {
            list.push(entry.as_str().ok_or(ERR_FETCH_OPTIONS_JSON)?.to_owned());
        }
        list
    } else {
        Vec::new()
    };
    let boost_providers =
        if let Some(boosts) = obj.get("boost_providers").and_then(JsonValue::as_array) {
            let mut list = Vec::with_capacity(boosts.len());
            for entry in boosts {
                let boost_obj = entry.as_object().ok_or(ERR_FETCH_OPTIONS_JSON)?;
                let provider = boost_obj
                    .get("provider")
                    .and_then(JsonValue::as_str)
                    .map(str::to_owned)
                    .ok_or(ERR_FETCH_OPTIONS_JSON)?;
                let delta = boost_obj
                    .get("delta")
                    .and_then(JsonValue::as_i64)
                    .ok_or(ERR_FETCH_OPTIONS_JSON)?;
                list.push((provider, delta));
            }
            list
        } else {
            Vec::new()
        };
    let return_scoreboard = obj.get("return_scoreboard").and_then(JsonValue::as_bool);
    Ok(LocalFetchOptions {
        verify_digests,
        verify_lengths,
        retry_budget,
        provider_failure_threshold,
        max_parallel,
        max_peers,
        chunker_handle,
        telemetry_region,
        telemetry,
        use_scoreboard,
        scoreboard_now_unix_secs,
        deny_providers,
        boost_providers,
        return_scoreboard,
    })
}

fn local_fetch_result_to_json(result: &LocalFetchResult) -> JsonValue {
    let mut root = JsonMap::new();
    root.insert(
        "chunk_count".into(),
        JsonValue::from(result.chunk_count as u64),
    );

    let provider_reports = result
        .outcome
        .provider_reports
        .iter()
        .map(|report| {
            let mut obj = JsonMap::new();
            obj.insert(
                "provider".into(),
                JsonValue::from(report.provider.id().as_str().to_owned()),
            );
            obj.insert("successes".into(), JsonValue::from(report.successes as u64));
            obj.insert("failures".into(), JsonValue::from(report.failures as u64));
            obj.insert("disabled".into(), JsonValue::from(report.disabled));
            JsonValue::Object(obj)
        })
        .collect::<Vec<_>>();
    root.insert(
        "provider_reports".into(),
        JsonValue::Array(provider_reports),
    );

    let receipts = result
        .outcome
        .chunk_receipts
        .iter()
        .map(|receipt| {
            let mut obj = JsonMap::new();
            obj.insert(
                "chunk_index".into(),
                JsonValue::from(receipt.chunk_index as u64),
            );
            obj.insert(
                "provider".into(),
                JsonValue::from(receipt.provider.as_str().to_owned()),
            );
            obj.insert("attempts".into(), JsonValue::from(receipt.attempts as u64));
            obj.insert("latency_ms".into(), JsonValue::from(receipt.latency_ms));
            obj.insert("bytes".into(), JsonValue::from(receipt.bytes as u64));
            JsonValue::Object(obj)
        })
        .collect::<Vec<_>>();
    root.insert("chunk_receipts".into(), JsonValue::Array(receipts));

    if let Some(scoreboard) = result.scoreboard.as_ref() {
        let entries = scoreboard
            .iter()
            .map(|entry| {
                let mut obj = JsonMap::new();
                obj.insert(
                    "provider_id".into(),
                    JsonValue::from(entry.provider_id.clone()),
                );
                obj.insert("alias".into(), JsonValue::from(entry.alias.clone()));
                obj.insert("raw_score".into(), JsonValue::from(entry.raw_score));
                obj.insert(
                    "normalized_weight".into(),
                    JsonValue::from(entry.normalized_weight),
                );
                obj.insert(
                    "eligibility".into(),
                    JsonValue::from(entry.eligibility.clone()),
                );
                JsonValue::Object(obj)
            })
            .collect::<Vec<_>>();
        root.insert("scoreboard".into(), JsonValue::Array(entries));
    } else {
        root.insert("scoreboard".into(), JsonValue::Null);
    }
    if let Some(region) = result.telemetry_region.as_deref() {
        root.insert("telemetry_region".into(), JsonValue::from(region));
    } else {
        root.insert("telemetry_region".into(), JsonValue::Null);
    }

    JsonValue::Object(root)
}

fn write_json_value(out_ptr: *mut *mut c_uchar, out_len: *mut c_ulong, value: &JsonValue) -> c_int {
    match norito::json::to_vec(value) {
        Ok(bytes) => unsafe { write_bytes(out_ptr, out_len, &bytes) }.map_or_else(|err| err, |_| 0),
        Err(_) => ERR_FETCH_EXECUTION,
    }
}

fn map_local_fetch_error(err: LocalFetchError) -> c_int {
    match err {
        LocalFetchError::NoProviders => ERR_FETCH_NO_PROVIDERS,
        LocalFetchError::DuplicateProvider(_) => ERR_FETCH_DUPLICATE_PROVIDER,
        LocalFetchError::ProviderPathMissing { .. } => ERR_FETCH_PROVIDER_PATH_MISSING,
        LocalFetchError::ProviderPathNotFile { .. } => ERR_FETCH_PROVIDER_PATH_NOT_FILE,
        LocalFetchError::InvalidMaxConcurrent => ERR_FETCH_INVALID_MAX_CONCURRENT,
        LocalFetchError::InvalidWeight => ERR_FETCH_INVALID_WEIGHT,
        LocalFetchError::InvalidPlan(_) => ERR_FETCH_PLAN_JSON,
        LocalFetchError::MissingScoreboardMetadata(_) => ERR_FETCH_SCOREBOARD_METADATA,
        LocalFetchError::ScoreboardExcludedAll => ERR_FETCH_SCOREBOARD_EXCLUDED,
        LocalFetchError::ScoreboardBuild(_) => ERR_FETCH_SCOREBOARD_BUILD,
        LocalFetchError::Fetch(_) => ERR_FETCH_EXECUTION,
        LocalFetchError::UnknownChunkerHandle(_) => ERR_FETCH_UNKNOWN_CHUNKER,
        LocalFetchError::IntegrityVerificationDisabled(_) => ERR_FETCH_OPTIONS_JSON,
    }
}

#[derive(Clone)]
struct DaProofSummaryOptions {
    sample_count: usize,
    sample_seed: u64,
    explicit_indexes: Vec<usize>,
}

impl DaProofSummaryOptions {
    fn from_raw(sample_count: c_ulong, sample_seed: u64, indexes: &[usize]) -> Result<Self, c_int> {
        let sample_count = usize::try_from(sample_count).map_err(|_| ERR_DA_PROOF_SUMMARY)?;
        Ok(Self {
            sample_count,
            sample_seed,
            explicit_indexes: indexes.to_vec(),
        })
    }
}

#[derive(Clone, Copy)]
enum ProofOrigin {
    Sampled,
    Explicit,
}

impl ProofOrigin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sampled => "sampled",
            Self::Explicit => "explicit",
        }
    }
}

struct ProofReport {
    origin: ProofOrigin,
    leaf_index: usize,
    proof: PorProof,
    verified: bool,
}

fn da_proof_summary_json(
    manifest_bytes: &[u8],
    payload_bytes: &[u8],
    options: &DaProofSummaryOptions,
) -> Result<JsonValue, c_int> {
    let manifest: DaManifestV1 =
        decode_from_bytes(manifest_bytes).map_err(|_| ERR_DA_PROOF_SUMMARY)?;
    let plan = build_plan_from_da_manifest(&manifest).map_err(|_| ERR_DA_PROOF_SUMMARY)?;
    let mut store = ChunkStore::with_profile(plan.chunk_profile);
    let mut ingest_source = InMemoryPayload::new(payload_bytes);
    store
        .ingest_plan_source(&plan, &mut ingest_source)
        .map_err(|_| ERR_DA_PROOF_SUMMARY)?;
    validate_manifest_consistency(&manifest, &store)?;

    let por_root = *store.por_tree().root();
    let mut reports = collect_sampled_proofs(&store, payload_bytes, options, &por_root)?;
    let mut explicit = collect_explicit_proofs(&store, payload_bytes, options, &por_root)?;
    reports.append(&mut explicit);

    let mut summary = JsonMap::new();
    summary.insert(
        "blob_hash_hex".into(),
        JsonValue::from(hex::encode(manifest.blob_hash.as_ref())),
    );
    summary.insert(
        "chunk_root_hex".into(),
        JsonValue::from(hex::encode(manifest.chunk_root.as_ref())),
    );
    summary.insert(
        "por_root_hex".into(),
        JsonValue::from(hex::encode(store.por_tree().root())),
    );
    summary.insert(
        "leaf_count".into(),
        value_from_usize(store.por_tree().leaf_count()),
    );
    summary.insert(
        "segment_count".into(),
        value_from_usize(store.por_tree().segment_count()),
    );
    summary.insert(
        "chunk_count".into(),
        value_from_usize(store.por_tree().chunks().len()),
    );
    summary.insert(
        "sample_count".into(),
        value_from_usize(options.sample_count),
    );
    summary.insert("sample_seed".into(), JsonValue::from(options.sample_seed));
    summary.insert("proof_count".into(), value_from_usize(reports.len()));
    let proof_values = reports.iter().map(proof_report_to_json).collect::<Vec<_>>();
    summary.insert("proofs".into(), JsonValue::Array(proof_values));
    Ok(JsonValue::Object(summary))
}

fn validate_manifest_consistency(manifest: &DaManifestV1, store: &ChunkStore) -> Result<(), c_int> {
    let blob_hash_bytes = manifest.blob_hash.as_ref();
    if store.payload_digest().as_bytes() != blob_hash_bytes {
        return Err(ERR_DA_PROOF_SUMMARY);
    }
    let chunk_root_bytes = manifest.chunk_root.as_ref();
    if store.por_tree().root() != chunk_root_bytes {
        return Err(ERR_DA_PROOF_SUMMARY);
    }
    Ok(())
}

fn collect_sampled_proofs(
    store: &ChunkStore,
    payload: &[u8],
    options: &DaProofSummaryOptions,
    por_root: &[u8; 32],
) -> Result<Vec<ProofReport>, c_int> {
    if options.sample_count == 0 {
        return Ok(Vec::new());
    }
    let mut source = InMemoryPayload::new(payload);
    let samples = store
        .sample_leaves_with(options.sample_count, options.sample_seed, &mut source)
        .map_err(chunk_store_error_code)?;
    Ok(samples
        .into_iter()
        .map(|(leaf_index, proof)| ProofReport {
            origin: ProofOrigin::Sampled,
            leaf_index,
            verified: proof.verify(por_root),
            proof,
        })
        .collect())
}

fn collect_explicit_proofs(
    store: &ChunkStore,
    payload: &[u8],
    options: &DaProofSummaryOptions,
    por_root: &[u8; 32],
) -> Result<Vec<ProofReport>, c_int> {
    if options.explicit_indexes.is_empty() {
        return Ok(Vec::new());
    }
    let mut source = InMemoryPayload::new(payload);
    let mut reports = Vec::with_capacity(options.explicit_indexes.len());
    let mut seen = HashSet::new();
    for &leaf_index in &options.explicit_indexes {
        if !seen.insert(leaf_index) {
            continue;
        }
        let (chunk_idx, segment_idx, inner_idx) = store
            .por_tree()
            .leaf_path(leaf_index)
            .ok_or(ERR_DA_PROOF_SUMMARY)?;
        let proof = store
            .por_tree()
            .prove_leaf_with(chunk_idx, segment_idx, inner_idx, &mut source)
            .map_err(chunk_store_error_code)?
            .ok_or(ERR_DA_PROOF_SUMMARY)?;
        reports.push(ProofReport {
            origin: ProofOrigin::Explicit,
            leaf_index,
            verified: proof.verify(por_root),
            proof,
        });
    }
    Ok(reports)
}

fn chunk_store_error_code(err: ChunkStoreError) -> c_int {
    tracing::debug!("chunk store error during DA proof summary: {err}");
    ERR_DA_PROOF_SUMMARY
}

fn digest_list_to_json(digests: &[[u8; 32]]) -> JsonValue {
    JsonValue::Array(
        digests
            .iter()
            .map(|digest| JsonValue::from(hex::encode(digest)))
            .collect(),
    )
}

fn proof_report_to_json(report: &ProofReport) -> JsonValue {
    let mut map = JsonMap::new();
    map.insert("origin".into(), JsonValue::from(report.origin.as_str()));
    map.insert("leaf_index".into(), value_from_usize(report.leaf_index));
    map.insert(
        "chunk_index".into(),
        value_from_usize(report.proof.chunk_index),
    );
    map.insert(
        "segment_index".into(),
        value_from_usize(report.proof.segment_index),
    );
    map.insert(
        "leaf_offset".into(),
        JsonValue::from(report.proof.leaf_offset),
    );
    map.insert(
        "leaf_length".into(),
        value_from_u32(report.proof.leaf_length),
    );
    map.insert(
        "segment_offset".into(),
        JsonValue::from(report.proof.segment_offset),
    );
    map.insert(
        "segment_length".into(),
        value_from_u32(report.proof.segment_length),
    );
    map.insert(
        "chunk_offset".into(),
        JsonValue::from(report.proof.chunk_offset),
    );
    map.insert(
        "chunk_length".into(),
        value_from_u32(report.proof.chunk_length),
    );
    map.insert(
        "payload_len".into(),
        JsonValue::from(report.proof.payload_len),
    );
    map.insert(
        "chunk_digest_hex".into(),
        JsonValue::from(hex::encode(report.proof.chunk_digest)),
    );
    map.insert(
        "chunk_root_hex".into(),
        JsonValue::from(hex::encode(report.proof.chunk_root)),
    );
    map.insert(
        "segment_digest_hex".into(),
        JsonValue::from(hex::encode(report.proof.segment_digest)),
    );
    map.insert(
        "leaf_digest_hex".into(),
        JsonValue::from(hex::encode(report.proof.leaf_digest)),
    );
    map.insert(
        "leaf_bytes_b64".into(),
        JsonValue::from(b64gp::STANDARD.encode(&report.proof.leaf_bytes)),
    );
    map.insert(
        "segment_leaves_hex".into(),
        digest_list_to_json(&report.proof.segment_leaves),
    );
    map.insert(
        "chunk_segments_hex".into(),
        digest_list_to_json(&report.proof.chunk_segments),
    );
    map.insert(
        "chunk_count".into(),
        JsonValue::from(report.proof.chunk_count),
    );
    map.insert(
        "chunk_merkle_path_hex".into(),
        digest_list_to_json(&report.proof.chunk_merkle_path),
    );
    map.insert("verified".into(), JsonValue::from(report.verified));
    JsonValue::Object(map)
}

fn value_from_usize(value: usize) -> JsonValue {
    JsonValue::from(u64::try_from(value).unwrap_or(u64::MAX))
}

fn value_from_u32(value: u32) -> JsonValue {
    JsonValue::from(u64::from(value))
}

unsafe fn write_sorafs_json_buffer(
    buffer: sorafs_ffi::SorafsReferenceFfiBuffer,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_json_ptr, out_json_len);
    if out_json_ptr.is_null() || out_json_len.is_null() {
        unsafe { sorafs_ffi::sorafs_reference_free_buffer(buffer) };
        return ERR_NULL_PTR;
    }
    let bytes = if buffer.ptr.is_null() || buffer.len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(buffer.ptr.cast_const(), buffer.len) }
    };
    let status =
        unsafe { write_bytes(out_json_ptr, out_json_len, bytes) }.map_or_else(|err| err, |_| 0);
    unsafe { sorafs_ffi::sorafs_reference_free_buffer(buffer) };
    status
}

unsafe fn write_sorafs_json_buffer_usize(
    buffer: sorafs_ffi::SorafsReferenceFfiBuffer,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut usize,
) -> c_int {
    if !out_json_ptr.is_null() {
        unsafe {
            *out_json_ptr = ptr::null_mut();
        }
    }
    if !out_json_len.is_null() {
        unsafe {
            *out_json_len = 0;
        }
    }
    if out_json_ptr.is_null() || out_json_len.is_null() {
        unsafe { sorafs_ffi::sorafs_reference_free_buffer(buffer) };
        return ERR_NULL_PTR;
    }
    let bytes = if buffer.ptr.is_null() || buffer.len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(buffer.ptr.cast_const(), buffer.len) }
    };
    let status = unsafe { write_bytes_usize(out_json_ptr, out_json_len, bytes) }
        .map_or_else(|err| err, |_| 0);
    unsafe { sorafs_ffi::sorafs_reference_free_buffer(buffer) };
    status
}

fn sorafs_reference_json_buffer_from_bytes(bytes: Vec<u8>) -> sorafs_ffi::SorafsReferenceFfiBuffer {
    let len = bytes.len();
    if len == 0 {
        return sorafs_ffi::SorafsReferenceFfiBuffer {
            ptr: ptr::null_mut(),
            len: 0,
        };
    }
    let ptr = Box::into_raw(bytes.into_boxed_slice()).cast::<u8>();
    sorafs_ffi::SorafsReferenceFfiBuffer { ptr, len }
}

fn sorafs_reference_invalid_pdp_kind_buffer(
    kind: u32,
    generated_at: u64,
) -> sorafs_ffi::SorafsReferenceFfiBuffer {
    let outcome = ValidationOutcomeV1::error(
        "SFS-FFI-001",
        "internal",
        format!("unsupported pdp_kind selector: {kind}"),
        "Use PDP selector 1 for commitment, 2 for challenge, or 3 for proof.",
        vec![
            "sorafs.reference.ffi".to_owned(),
            "sorafs.reference.code.SFS-FFI-001".to_owned(),
        ],
        vec![ValidationContextFieldV1::new("pdp_kind", kind.to_string())],
        Vec::new(),
        generated_at,
    );
    match norito::json::to_string_pretty(&outcome) {
        Ok(mut rendered) => {
            rendered.push('\n');
            sorafs_reference_json_buffer_from_bytes(rendered.into_bytes())
        }
        Err(_) => sorafs_reference_json_buffer_from_bytes(
            b"{\"status\":\"Error\",\"code\":\"SFS-FFI-001\",\"category\":\"internal\",\"message\":\"unsupported PDP selector\",\"action\":\"Use a supported PDP selector.\",\"docs_url\":\"https://docs.iroha.tech/\",\"telemetry_tags\":[\"sorafs.reference.ffi\",\"sorafs.reference.code.SFS-FFI-001\"],\"context\":[],\"inputs\":[],\"version\":1,\"generated_at\":0}\n".to_vec(),
        ),
    }
}

fn sorafs_reference_orderbook_kind_from_bridge(
    kind: u32,
) -> Result<OrderbookValidationPayloadKindV1, c_int> {
    match kind {
        sorafs_ffi::SORAFS_REFERENCE_ORDERBOOK_KIND_ORDER_REQUEST => {
            Ok(OrderbookValidationPayloadKindV1::OrderRequest)
        }
        sorafs_ffi::SORAFS_REFERENCE_ORDERBOOK_KIND_ORDER_CANCEL => {
            Ok(OrderbookValidationPayloadKindV1::OrderCancel)
        }
        sorafs_ffi::SORAFS_REFERENCE_ORDERBOOK_KIND_TRADE_EVENT => {
            Ok(OrderbookValidationPayloadKindV1::TradeEvent)
        }
        sorafs_ffi::SORAFS_REFERENCE_ORDERBOOK_KIND_SETTLEMENT_CHANNEL => {
            Ok(OrderbookValidationPayloadKindV1::SettlementChannel)
        }
        sorafs_ffi::SORAFS_REFERENCE_ORDERBOOK_KIND_SETTLEMENT_RECEIPT => {
            Ok(OrderbookValidationPayloadKindV1::SettlementReceipt)
        }
        _ => Err(ERR_SORAFS_REFERENCE),
    }
}

fn sorafs_reference_orderbook_signing_error_code(error: &OrderbookPayloadSigningError) -> c_int {
    match error {
        OrderbookPayloadSigningError::InvalidSigningKeyLength { .. }
        | OrderbookPayloadSigningError::InvalidSigningKeyMaterial => ERR_PRIVATE_KEY_PARSE,
        OrderbookPayloadSigningError::UnsupportedPayloadKind { .. }
        | OrderbookPayloadSigningError::Decode { .. }
        | OrderbookPayloadSigningError::Sign { .. }
        | OrderbookPayloadSigningError::Encode { .. } => ERR_SORAFS_REFERENCE,
    }
}

unsafe fn write_sorafs_signed_result(
    result: Result<Vec<u8>, c_int>,
    out_ptr: *mut *mut c_uchar,
    out_len: *mut c_ulong,
) -> c_int {
    match result {
        Ok(bytes) => unsafe { write_bytes(out_ptr, out_len, &bytes) }.map_or_else(|err| err, |_| 0),
        Err(code) => code,
    }
}

fn sorafs_orderbook_side_from_bridge(code: u32) -> Result<OrderSideV1, c_int> {
    match code {
        SORAFS_ORDERBOOK_SIDE_BID => Ok(OrderSideV1::Bid),
        SORAFS_ORDERBOOK_SIDE_ASK => Ok(OrderSideV1::Ask),
        _ => Err(ERR_SORAFS_REFERENCE),
    }
}

fn sorafs_orderbook_tier_from_bridge(code: u32) -> Result<OrderTierV1, c_int> {
    match code {
        SORAFS_ORDERBOOK_TIER_HOT => Ok(OrderTierV1::Hot),
        SORAFS_ORDERBOOK_TIER_WARM => Ok(OrderTierV1::Warm),
        SORAFS_ORDERBOOK_TIER_ARCHIVE => Ok(OrderTierV1::Archive),
        _ => Err(ERR_SORAFS_REFERENCE),
    }
}

fn sorafs_orderbook_cancel_reason_from_bridge(code: u32) -> Result<OrderCancelReasonV1, c_int> {
    match code {
        SORAFS_ORDERBOOK_CANCEL_REASON_OWNER_REQUESTED => Ok(OrderCancelReasonV1::OwnerRequested),
        SORAFS_ORDERBOOK_CANCEL_REASON_EXPIRED => Ok(OrderCancelReasonV1::Expired),
        SORAFS_ORDERBOOK_CANCEL_REASON_GOVERNANCE => Ok(OrderCancelReasonV1::Governance),
        SORAFS_ORDERBOOK_CANCEL_REASON_REPLACED => Ok(OrderCancelReasonV1::Replaced),
        _ => Err(ERR_SORAFS_REFERENCE),
    }
}

fn sorafs_fee_bps_from_bridge(value: u32) -> Result<u16, c_int> {
    u16::try_from(value).map_err(|_| ERR_SORAFS_REFERENCE)
}

fn sorafs_xor_quantity_from_bytes(bytes: &[u8]) -> Result<XorQuantity, c_int> {
    if bytes.len() > 155 {
        return Err(ERR_SORAFS_REFERENCE);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ERR_UTF8)?;
    let quantity = text
        .parse::<XorQuantity>()
        .map_err(|_| ERR_SORAFS_REFERENCE)?;
    if quantity.to_string() != text {
        return Err(ERR_SORAFS_REFERENCE);
    }
    Ok(quantity)
}

unsafe fn sorafs_read_fixed32(ptr_: *const c_uchar, len: c_ulong) -> Result<[u8; 32], c_int> {
    if ptr_.is_null() || len as usize != 32 {
        return Err(ERR_SORAFS_REFERENCE);
    }
    let bytes = unsafe { slice::from_raw_parts(ptr_, 32) };
    let mut out = [0u8; 32];
    out.copy_from_slice(bytes);
    Ok(out)
}

unsafe fn sorafs_read_orderbook_provider_id(
    ptr_: *const c_uchar,
    len: c_ulong,
) -> Result<Option<[u8; 32]>, c_int> {
    if len == 0 {
        return Ok(None);
    }
    let provider_id = unsafe { sorafs_read_fixed32(ptr_, len) }?;
    if provider_id == [0; 32] {
        return Err(ERR_SORAFS_REFERENCE);
    }
    Ok(Some(provider_id))
}

unsafe fn sorafs_read_orderbook_owner_account(
    ptr_: *const c_uchar,
    len: c_ulong,
) -> Result<Vec<u8>, c_int> {
    let len_usize = usize::try_from(len).map_err(|_| ERR_SORAFS_REFERENCE)?;
    if len_usize == 0 || len_usize > ORDERBOOK_OWNER_ACCOUNT_MAX_BYTES_V1 {
        return Err(ERR_SORAFS_REFERENCE);
    }
    let bytes = unsafe { read_vec_bytes(ptr_, len) }.map_err(|err| err.code())?;
    Ok(bytes)
}

unsafe fn sorafs_read_xor_quantity(
    ptr_: *const c_uchar,
    len: c_ulong,
) -> Result<XorQuantity, c_int> {
    let bytes = unsafe { read_vec_bytes(ptr_, len) }.map_err(|err| err.code())?;
    sorafs_xor_quantity_from_bytes(&bytes)
}

unsafe fn sorafs_reference_validate_pdp_payload_buffer(
    kind: u32,
    bytes_ptr: *const c_uchar,
    bytes_len: c_ulong,
    label_ptr: *const c_uchar,
    label_len: c_ulong,
    generated_at: u64,
) -> sorafs_ffi::SorafsReferenceFfiBuffer {
    let bytes_len = bytes_len as usize;
    let label_len = label_len as usize;
    match kind {
        SORAFS_REFERENCE_PDP_KIND_COMMITMENT => unsafe {
            sorafs_ffi::sorafs_reference_validate_pdp_commitment_json(
                bytes_ptr,
                bytes_len,
                label_ptr,
                label_len,
                generated_at,
            )
        },
        SORAFS_REFERENCE_PDP_KIND_CHALLENGE => unsafe {
            sorafs_ffi::sorafs_reference_validate_pdp_challenge_json(
                bytes_ptr,
                bytes_len,
                label_ptr,
                label_len,
                generated_at,
            )
        },
        SORAFS_REFERENCE_PDP_KIND_PROOF => unsafe {
            sorafs_ffi::sorafs_reference_validate_pdp_proof_json(
                bytes_ptr,
                bytes_len,
                label_ptr,
                label_len,
                generated_at,
            )
        },
        other => sorafs_reference_invalid_pdp_kind_buffer(other, generated_at),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_orderbook_json(
    kind: u32,
    bytes_ptr: *const c_uchar,
    bytes_len: c_ulong,
    label_ptr: *const c_uchar,
    label_len: c_ulong,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_orderbook_json(
            kind,
            bytes_ptr,
            bytes_len as usize,
            label_ptr,
            label_len as usize,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer(buffer, out_json_ptr, out_json_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_pop_json(
    kind: u32,
    bytes_ptr: *const c_uchar,
    bytes_len: c_ulong,
    label_ptr: *const c_uchar,
    label_len: c_ulong,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_pop_json(
            kind,
            bytes_ptr,
            bytes_len as usize,
            label_ptr,
            label_len as usize,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer(buffer, out_json_ptr, out_json_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_hedging_json(
    kind: u32,
    bytes_ptr: *const c_uchar,
    bytes_len: c_ulong,
    label_ptr: *const c_uchar,
    label_len: c_ulong,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_hedging_json(
            kind,
            bytes_ptr,
            bytes_len as usize,
            label_ptr,
            label_len as usize,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer(buffer, out_json_ptr, out_json_len) }
}

#[doc = "Validate one canonical appeal-finance `CancelAssetLock` V1 payload.\n\nThe returned `ValidationOutcomeV1` JSON allocation must be released with\n[`connect_norito_free`].\n\n# Safety\nEvery non-null input pointer must remain valid for its corresponding length\nuntil this function returns. Output pointers must be valid for writes."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_appeal_finance_cancel_asset_lock_json(
    bytes_ptr: *const c_uchar,
    bytes_len: c_ulong,
    label_ptr: *const c_uchar,
    label_len: c_ulong,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_appeal_finance_cancel_asset_lock_json(
            bytes_ptr,
            bytes_len as usize,
            label_ptr,
            label_len as usize,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer(buffer, out_json_ptr, out_json_len) }
}

#[doc = "Validate a bounded heterogeneous SoraFS fixture bundle and all supported\nmanifest, provider, challenge, proof, repair, and orderbook cross-links.\n\nThe returned `ValidationOutcomeV1` JSON allocation must be released with\n[`connect_norito_free`].\n\n# Safety\nEvery non-null descriptor and nested pointer must remain valid for its\ncorresponding length until this function returns. Output pointers must be\nvalid for writes."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_bundle_json(
    payloads_ptr: *const ConnectNoritoSorafsReferenceBundlePayload,
    payloads_len: usize,
    now: u64,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut usize,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_bundle_json(
            payloads_ptr,
            payloads_len,
            now,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer_usize(buffer, out_json_ptr, out_json_len) }
}

#[doc = "Validate one canonical SoraFS governance log node against its expected CID.\n\nThe expected node CID is required and must contain exactly 32 bytes. The\nreturned `ValidationOutcomeV1` JSON allocation must be released with\n[`connect_norito_free`].\n\n# Safety\nEvery non-null input pointer must remain valid for its corresponding length\nuntil this function returns. Output pointers must be valid for writes."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_governance_json(
    bytes_ptr: *const c_uchar,
    bytes_len: usize,
    label_ptr: *const c_uchar,
    label_len: usize,
    expected_node_cid_ptr: *const c_uchar,
    expected_node_cid_len: usize,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut usize,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_governance_json(
            bytes_ptr,
            bytes_len,
            label_ptr,
            label_len,
            expected_node_cid_ptr,
            expected_node_cid_len,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer_usize(buffer, out_json_ptr, out_json_len) }
}

#[doc = "Validate one canonical SoraFS governance DAG block.\n\nThe returned `ValidationOutcomeV1` JSON allocation must be released with\n[`connect_norito_free`].\n\n# Safety\nEvery non-null input pointer must remain valid for its corresponding length\nuntil this function returns. Output pointers must be valid for writes."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_governance_dag_block_json(
    bytes_ptr: *const c_uchar,
    bytes_len: usize,
    label_ptr: *const c_uchar,
    label_len: usize,
    expected_block_cid_ptr: *const c_uchar,
    expected_block_cid_len: usize,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut usize,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_governance_dag_block_json(
            bytes_ptr,
            bytes_len,
            label_ptr,
            label_len,
            expected_block_cid_ptr,
            expected_block_cid_len,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer_usize(buffer, out_json_ptr, out_json_len) }
}

#[doc = "Validate a signed SoraFS governance DAG head against an ordered root history\nor exact checkpoint-anchored tail.\n\nThe returned `ValidationOutcomeV1` JSON allocation must be released with\n[`connect_norito_free`].\n\n# Safety\nEvery non-null input pointer, descriptor, and nested descriptor pointer must\nremain valid for its corresponding length until this function returns.\nOutput pointers must be valid for writes."]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_governance_dag_head_chain_json(
    head_ptr: *const c_uchar,
    head_len: usize,
    head_label_ptr: *const c_uchar,
    head_label_len: usize,
    blocks_ptr: *const ConnectNoritoSorafsReferenceInput,
    blocks_len: usize,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut usize,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_governance_dag_head_chain_json(
            head_ptr,
            head_len,
            head_label_ptr,
            head_label_len,
            blocks_ptr,
            blocks_len,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer_usize(buffer, out_json_ptr, out_json_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_sign_orderbook_payload(
    kind: u32,
    bytes_ptr: *const c_uchar,
    bytes_len: c_ulong,
    private_key_ptr: *const c_uchar,
    private_key_len: c_ulong,
    out_signed_ptr: *mut *mut c_uchar,
    out_signed_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_signed_ptr, out_signed_len);
    if out_signed_ptr.is_null() || out_signed_len.is_null() {
        return ERR_NULL_PTR;
    }
    let result = (|| {
        let kind = sorafs_reference_orderbook_kind_from_bridge(kind)?;
        let payload = unsafe { read_vec_bytes(bytes_ptr, bytes_len) }.map_err(|err| err.code())?;
        let private_key = Zeroizing::new(
            unsafe { read_vec_bytes(private_key_ptr, private_key_len) }
                .map_err(|err| err.code())?,
        );
        sign_orderbook_payload_bytes_ed25519_v1(kind, &payload, private_key.as_slice())
            .map_err(|error| sorafs_reference_orderbook_signing_error_code(&error))
    })();
    unsafe { write_sorafs_signed_result(result, out_signed_ptr, out_signed_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_derive_orderbook_order_id(
    owner_account_ptr: *const c_uchar,
    owner_account_len: c_ulong,
    nonce: u64,
    out_order_id_ptr: *mut c_uchar,
    out_order_id_len: c_ulong,
) -> c_int {
    if out_order_id_ptr.is_null() || out_order_id_len as usize != 32 || nonce == 0 {
        return ERR_SORAFS_REFERENCE;
    }
    let owner_account = match unsafe {
        sorafs_read_orderbook_owner_account(owner_account_ptr, owner_account_len)
    } {
        Ok(value) => value,
        Err(code) => return code,
    };
    let order_id = derive_orderbook_order_id_v1(&owner_account, nonce);
    unsafe {
        ptr::copy_nonoverlapping(order_id.as_ptr(), out_order_id_ptr, order_id.len());
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_build_signed_orderbook_order_request(
    order_id_ptr: *const c_uchar,
    order_id_len: c_ulong,
    side: u32,
    tier: u32,
    price_per_gib_ptr: *const c_uchar,
    price_per_gib_len: c_ulong,
    quantity_gib: u64,
    remaining_gib: u64,
    owner_account_ptr: *const c_uchar,
    owner_account_len: c_ulong,
    provider_id_ptr: *const c_uchar,
    provider_id_len: c_ulong,
    expiry_unix: u64,
    nonce: u64,
    maker_fee_bps: u32,
    taker_fee_bps: u32,
    private_key_ptr: *const c_uchar,
    private_key_len: c_ulong,
    out_signed_ptr: *mut *mut c_uchar,
    out_signed_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_signed_ptr, out_signed_len);
    if out_signed_ptr.is_null() || out_signed_len.is_null() {
        return ERR_NULL_PTR;
    }
    let result = (|| {
        let private_key = Zeroizing::new(
            unsafe { read_vec_bytes(private_key_ptr, private_key_len) }
                .map_err(|err| err.code())?,
        );
        let supplied_order_id = unsafe { sorafs_read_fixed32(order_id_ptr, order_id_len) }?;
        let owner_account =
            unsafe { sorafs_read_orderbook_owner_account(owner_account_ptr, owner_account_len) }?;
        if nonce == 0 || supplied_order_id != derive_orderbook_order_id_v1(&owner_account, nonce) {
            return Err(ERR_SORAFS_REFERENCE);
        }
        let fields = OrderbookOrderRequestFieldsV1 {
            side: sorafs_orderbook_side_from_bridge(side)?,
            tier: sorafs_orderbook_tier_from_bridge(tier)?,
            price_per_gib: unsafe {
                sorafs_read_xor_quantity(price_per_gib_ptr, price_per_gib_len)
            }?,
            quantity_gib,
            remaining_gib,
            owner_account,
            provider_id: unsafe {
                sorafs_read_orderbook_provider_id(provider_id_ptr, provider_id_len)
            }?,
            expiry_unix,
            nonce,
            maker_fee_bps: sorafs_fee_bps_from_bridge(maker_fee_bps)?,
            taker_fee_bps: sorafs_fee_bps_from_bridge(taker_fee_bps)?,
        };
        build_signed_orderbook_order_request_bytes_ed25519_v1(fields, private_key.as_slice())
            .map_err(|error| sorafs_reference_orderbook_signing_error_code(&error))
    })();
    unsafe { write_sorafs_signed_result(result, out_signed_ptr, out_signed_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_build_signed_orderbook_order_cancel(
    order_id_ptr: *const c_uchar,
    order_id_len: c_ulong,
    owner_account_ptr: *const c_uchar,
    owner_account_len: c_ulong,
    reason: u32,
    nonce: u64,
    private_key_ptr: *const c_uchar,
    private_key_len: c_ulong,
    out_signed_ptr: *mut *mut c_uchar,
    out_signed_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_signed_ptr, out_signed_len);
    if out_signed_ptr.is_null() || out_signed_len.is_null() {
        return ERR_NULL_PTR;
    }
    let result = (|| {
        let private_key = Zeroizing::new(
            unsafe { read_vec_bytes(private_key_ptr, private_key_len) }
                .map_err(|err| err.code())?,
        );
        let fields = OrderbookOrderCancelFieldsV1 {
            order_id: unsafe { sorafs_read_fixed32(order_id_ptr, order_id_len) }?,
            owner_account: unsafe {
                sorafs_read_orderbook_owner_account(owner_account_ptr, owner_account_len)
            }?,
            reason: sorafs_orderbook_cancel_reason_from_bridge(reason)?,
            nonce,
        };
        build_signed_orderbook_order_cancel_bytes_ed25519_v1(fields, private_key.as_slice())
            .map_err(|error| sorafs_reference_orderbook_signing_error_code(&error))
    })();
    unsafe { write_sorafs_signed_result(result, out_signed_ptr, out_signed_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_build_signed_orderbook_settlement_receipt(
    receipt_id_ptr: *const c_uchar,
    receipt_id_len: c_ulong,
    channel_id_ptr: *const c_uchar,
    channel_id_len: c_ulong,
    trade_id_ptr: *const c_uchar,
    trade_id_len: c_ulong,
    range_start: u64,
    range_end: u64,
    chunk_hash_ptr: *const c_uchar,
    chunk_hash_len: c_ulong,
    bytes_delivered: u64,
    xor_debited_ptr: *const c_uchar,
    xor_debited_len: c_ulong,
    provider_credit_ptr: *const c_uchar,
    provider_credit_len: c_ulong,
    fee_amount_ptr: *const c_uchar,
    fee_amount_len: c_ulong,
    issued_at_unix: u64,
    private_key_ptr: *const c_uchar,
    private_key_len: c_ulong,
    out_signed_ptr: *mut *mut c_uchar,
    out_signed_len: *mut c_ulong,
) -> c_int {
    clear_bridge_output(out_signed_ptr, out_signed_len);
    if out_signed_ptr.is_null() || out_signed_len.is_null() {
        return ERR_NULL_PTR;
    }
    let result = (|| {
        let private_key = Zeroizing::new(
            unsafe { read_vec_bytes(private_key_ptr, private_key_len) }
                .map_err(|err| err.code())?,
        );
        let fields = OrderbookSettlementReceiptFieldsV1 {
            receipt_id: unsafe { sorafs_read_fixed32(receipt_id_ptr, receipt_id_len) }?,
            channel_id: unsafe { sorafs_read_fixed32(channel_id_ptr, channel_id_len) }?,
            trade_id: unsafe { sorafs_read_fixed32(trade_id_ptr, trade_id_len) }?,
            range_start,
            range_end,
            chunk_hash: unsafe { sorafs_read_fixed32(chunk_hash_ptr, chunk_hash_len) }?,
            bytes_delivered,
            xor_debited: unsafe { sorafs_read_xor_quantity(xor_debited_ptr, xor_debited_len) }?,
            provider_credit: unsafe {
                sorafs_read_xor_quantity(provider_credit_ptr, provider_credit_len)
            }?,
            fee_amount: unsafe { sorafs_read_xor_quantity(fee_amount_ptr, fee_amount_len) }?,
            issued_at_unix,
        };
        build_signed_orderbook_settlement_receipt_bytes_ed25519_v1(fields, private_key.as_slice())
            .map_err(|error| sorafs_reference_orderbook_signing_error_code(&error))
    })();
    unsafe { write_sorafs_signed_result(result, out_signed_ptr, out_signed_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_pdp_payload_json(
    kind: u32,
    bytes_ptr: *const c_uchar,
    bytes_len: c_ulong,
    label_ptr: *const c_uchar,
    label_len: c_ulong,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    let buffer = unsafe {
        sorafs_reference_validate_pdp_payload_buffer(
            kind,
            bytes_ptr,
            bytes_len,
            label_ptr,
            label_len,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer(buffer, out_json_ptr, out_json_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_pdp_commitment_challenge_json(
    commitment_ptr: *const c_uchar,
    commitment_len: c_ulong,
    commitment_label_ptr: *const c_uchar,
    commitment_label_len: c_ulong,
    challenge_ptr: *const c_uchar,
    challenge_len: c_ulong,
    challenge_label_ptr: *const c_uchar,
    challenge_label_len: c_ulong,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_pdp_commitment_challenge_json(
            commitment_ptr,
            commitment_len as usize,
            commitment_label_ptr,
            commitment_label_len as usize,
            challenge_ptr,
            challenge_len as usize,
            challenge_label_ptr,
            challenge_label_len as usize,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer(buffer, out_json_ptr, out_json_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_pdp_challenge_proof_json(
    challenge_ptr: *const c_uchar,
    challenge_len: c_ulong,
    challenge_label_ptr: *const c_uchar,
    challenge_label_len: c_ulong,
    proof_ptr: *const c_uchar,
    proof_len: c_ulong,
    proof_label_ptr: *const c_uchar,
    proof_label_len: c_ulong,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_pdp_challenge_proof_json(
            challenge_ptr,
            challenge_len as usize,
            challenge_label_ptr,
            challenge_label_len as usize,
            proof_ptr,
            proof_len as usize,
            proof_label_ptr,
            proof_label_len as usize,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer(buffer, out_json_ptr, out_json_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_reference_validate_pdp_bundle_json(
    commitment_ptr: *const c_uchar,
    commitment_len: c_ulong,
    commitment_label_ptr: *const c_uchar,
    commitment_label_len: c_ulong,
    challenge_ptr: *const c_uchar,
    challenge_len: c_ulong,
    challenge_label_ptr: *const c_uchar,
    challenge_label_len: c_ulong,
    proof_ptr: *const c_uchar,
    proof_len: c_ulong,
    proof_label_ptr: *const c_uchar,
    proof_label_len: c_ulong,
    generated_at: u64,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    let buffer = unsafe {
        sorafs_ffi::sorafs_reference_validate_pdp_json(
            commitment_ptr,
            commitment_len as usize,
            commitment_label_ptr,
            commitment_label_len as usize,
            challenge_ptr,
            challenge_len as usize,
            challenge_label_ptr,
            challenge_label_len as usize,
            proof_ptr,
            proof_len as usize,
            proof_label_ptr,
            proof_label_len as usize,
            generated_at,
        )
    };
    unsafe { write_sorafs_json_buffer(buffer, out_json_ptr, out_json_len) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_sorafs_local_fetch(
    plan_ptr: *const c_char,
    plan_len: c_ulong,
    providers_ptr: *const c_char,
    providers_len: c_ulong,
    options_ptr: *const c_char,
    options_len: c_ulong,
    out_payload_ptr: *mut *mut c_uchar,
    out_payload_len: *mut c_ulong,
    out_report_ptr: *mut *mut c_uchar,
    out_report_len: *mut c_ulong,
) -> c_int {
    if out_payload_ptr.is_null()
        || out_payload_len.is_null()
        || out_report_ptr.is_null()
        || out_report_len.is_null()
    {
        return ERR_NULL_PTR;
    }

    let plan_str = match unsafe { read_string_bridge(plan_ptr, plan_len) } {
        Ok(value) => value,
        Err(err) => return err.code(),
    };
    let plan_json: JsonValue = match norito::json::from_str(&plan_str) {
        Ok(value) => value,
        Err(_) => return ERR_FETCH_PLAN_JSON,
    };

    let providers_str = match unsafe { read_string_bridge(providers_ptr, providers_len) } {
        Ok(value) => value,
        Err(err) => return err.code(),
    };
    let providers_json: JsonValue = match norito::json::from_str(&providers_str) {
        Ok(value) => value,
        Err(_) => return ERR_FETCH_PROVIDERS_JSON,
    };
    let providers = match providers_from_json(&providers_json) {
        Ok(list) => list,
        Err(code) => return code,
    };

    let options = if options_ptr.is_null() || options_len == 0 {
        LocalFetchOptions::default()
    } else {
        let options_str = match unsafe { read_string_bridge(options_ptr, options_len) } {
            Ok(value) => value,
            Err(err) => return err.code(),
        };
        let options_json: JsonValue = match norito::json::from_str(&options_str) {
            Ok(value) => value,
            Err(_) => return ERR_FETCH_OPTIONS_JSON,
        };
        match options_from_json(&options_json) {
            Ok(opts) => opts,
            Err(code) => return code,
        }
    };

    let result = match local_fetch::execute_local_fetch(&plan_json, providers, options) {
        Ok(result) => result,
        Err(err) => return map_local_fetch_error(err),
    };

    let payload = result.outcome.assemble_payload();
    let report_json = local_fetch_result_to_json(&result);

    let payload_code = unsafe { write_bytes(out_payload_ptr, out_payload_len, &payload) }
        .map_or_else(|err| err, |_| 0);
    if payload_code != 0 {
        return payload_code;
    }

    write_json_value(out_report_ptr, out_report_len, &report_json)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_da_proof_summary(
    manifest_ptr: *const c_uchar,
    manifest_len: c_ulong,
    payload_ptr: *const c_uchar,
    payload_len: c_ulong,
    sample_count: c_ulong,
    sample_seed: u64,
    leaf_indexes_ptr: *const c_ulong,
    leaf_indexes_len: c_ulong,
    out_json_ptr: *mut *mut c_uchar,
    out_json_len: *mut c_ulong,
) -> c_int {
    if out_json_ptr.is_null() || out_json_len.is_null() {
        return ERR_NULL_PTR;
    }
    if manifest_ptr.is_null() || payload_ptr.is_null() {
        return ERR_NULL_PTR;
    }
    if manifest_len == 0 || payload_len == 0 {
        return ERR_DA_PROOF_SUMMARY;
    }

    let manifest_bytes = unsafe { slice::from_raw_parts(manifest_ptr, manifest_len as usize) };
    let payload_bytes = unsafe { slice::from_raw_parts(payload_ptr, payload_len as usize) };

    let mut explicit_indexes = Vec::new();
    if leaf_indexes_len > 0 {
        if leaf_indexes_ptr.is_null() {
            return ERR_NULL_PTR;
        }
        let raw = unsafe { slice::from_raw_parts(leaf_indexes_ptr, leaf_indexes_len as usize) };
        explicit_indexes.reserve(raw.len());
        for value in raw {
            match usize::try_from(*value) {
                Ok(idx) => explicit_indexes.push(idx),
                Err(_) => return ERR_DA_PROOF_SUMMARY,
            }
        }
    }

    let options =
        match DaProofSummaryOptions::from_raw(sample_count, sample_seed, &explicit_indexes) {
            Ok(opts) => opts,
            Err(code) => return code,
        };

    match da_proof_summary_json(manifest_bytes, payload_bytes, &options) {
        Ok(json) => write_json_value(out_json_ptr, out_json_len, &json),
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn connect_norito_blake3_hash(
    payload_ptr: *const c_uchar,
    payload_len: c_ulong,
    out_digest_ptr: *mut *mut c_uchar,
    out_digest_len: *mut c_ulong,
) -> c_int {
    if out_digest_ptr.is_null() || out_digest_len.is_null() {
        return ERR_NULL_PTR;
    }
    let payload = if payload_len == 0 {
        &[]
    } else {
        if payload_ptr.is_null() {
            return ERR_NULL_PTR;
        }
        unsafe { slice::from_raw_parts(payload_ptr, payload_len as usize) }
    };
    let digest = blake3_hash(payload);
    match unsafe { write_bytes(out_digest_ptr, out_digest_len, digest.as_bytes()) } {
        Ok(()) => 0,
        Err(code) => code,
    }
}

// JNI surface for the uniquely named, non-shipping Android candidate lab.
// Every export is absent unless the lab feature is explicitly selected.
jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeBridgeAbiVersion args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jint => {
    offline::KAGEMUSHA_RECURSIVE_SPEND_NATIVE_BRIDGE_ABI_V4 as jint
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeProductionCapabilityObservedV4 args [_env: JNIEnv<'_>, _class: JClass<'_>,] -> jboolean => {
    if offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeArtifactBeginV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, candidate: JByteArray<'_>, candidate_sha256: JByteArray<'_>, artifact_sha256: JByteArray<'_>,] -> jlong => {
    java_native_kagemusha_candidate_lab_artifact_begin_v4(
        &mut env,
        candidate,
        candidate_sha256,
        artifact_sha256,
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeArtifactWriteV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, handle: jlong, chunk: JByteArray<'_>,] => {
    let env = &mut env;
    let result = (|| -> Result<(), String> {
        let handle = java_positive_u64(handle, "candidate-lab artifact handle must be positive")?;
        let chunk = read_java_byte_array_bounded(
            env,
            &chunk,
            "chunk",
            KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_JNI_MAX_CHUNK_BYTES_V4,
        )
        .ok_or_else(|| "candidate-lab artifact chunk is invalid".to_owned())?;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_write_v4(
                handle,
                chunk.as_ptr(),
                c_ulong::try_from(chunk.len())
                    .map_err(|_| "candidate-lab chunk exceeds native range".to_owned())?,
            )
        };
        java_native_status(status, "candidate-lab artifact write")
    })();
    if let Err(message) = result {
        throw_java_illegal_state(env, message);
    }
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeArtifactFinalizeV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, handle: jlong,] => {
    java_native_kagemusha_candidate_lab_artifact_finish_v4(&mut env, handle, false);
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeArtifactCancelV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, handle: jlong,] => {
    java_native_kagemusha_candidate_lab_artifact_finish_v4(&mut env, handle, true);
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeArtifactSetInstallV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, candidate: JByteArray<'_>, candidate_sha256: JByteArray<'_>, handles: JLongArray<'_>,] => {
    let env = &mut env;
    let candidate_norito = candidate;
    let result = (|| -> Result<(), String> {
        let _permit = try_preacquire_kagemusha_heavy_proof_permit_v4().map_err(|_| {
            "candidate-lab Kagemusha artifact-set install is busy; retry after the active proof completes"
                .to_owned()
        })?;
        let candidate = read_java_byte_array_bounded(
            env,
            &candidate_norito,
            "candidateRecordNorito",
            KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha candidate record".to_owned())?;
        let digest = read_java_byte_array_bounded(
            env,
            &candidate_sha256,
            "candidateRecordSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .filter(|digest| digest.len() == KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4)
        .ok_or_else(|| "candidateRecordSha256 must contain 32 bytes".to_owned())?;
        if env
            .get_array_length(&handles)
            .map_err(|error| format!("failed to read candidate-lab handles: {error}"))?
            != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 as i32
        {
            return Err("candidate-lab install requires exactly eight ordered handles".to_owned());
        }
        let mut jni_handles = [0_i64; KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4];
        env.get_long_array_region(&handles, 0, &mut jni_handles)
            .map_err(|error| format!("failed to read candidate-lab handles: {error}"))?;
        let mut native_handles = [0_u64; KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4];
        for (native, handle) in native_handles.iter_mut().zip(jni_handles) {
            *native = java_positive_u64(handle, "candidate-lab handles must be positive")?;
        }
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_install_v4(
                candidate.as_ptr(),
                c_ulong::try_from(candidate.len())
                    .map_err(|_| "candidate record exceeds native range".to_owned())?,
                digest.as_ptr(),
                32,
                native_handles.as_ptr(),
                KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4 as c_ulong,
            )
        };
        java_native_status(status, "candidate-lab install")
    })();
    if let Err(message) = result {
        throw_java_illegal_state(env, message);
    }
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeArtifactSetIsInstalledV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, candidate: JByteArray<'_>, candidate_sha256: JByteArray<'_>,] -> jboolean => {
    let env = &mut env;
    let candidate_norito = candidate;
    let result = (|| -> Result<bool, String> {
        let candidate = read_java_byte_array_bounded(
            env,
            &candidate_norito,
            "candidateRecordNorito",
            KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_MAX_CANDIDATE_BYTES_V4 as usize,
        )
        .ok_or_else(|| "invalid Kagemusha candidate record".to_owned())?;
        let digest = read_java_byte_array_bounded(
            env,
            &candidate_sha256,
            "candidateRecordSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .filter(|digest| digest.len() == KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4)
        .ok_or_else(|| "candidateRecordSha256 must contain 32 bytes".to_owned())?;
        let mut installed = 0_u8;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_is_installed_v4(
                candidate.as_ptr(),
                c_ulong::try_from(candidate.len())
                    .map_err(|_| "candidate record exceeds native range".to_owned())?,
                digest.as_ptr(),
                32,
                &mut installed,
            )
        };
        if status != 0 || installed > 1 {
            return Err(format!(
                "candidate-lab installed check rejected with native status {status}"
            ));
        }
        Ok(installed == 1)
    })();
    match result {
        Ok(true) => JNI_TRUE,
        Ok(false) => JNI_FALSE,
        Err(message) => {
            throw_java_illegal_state(env, message);
            JNI_FALSE
        }
    }
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeAcceptedIdentityV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>,] -> jobjectArray => {
    let env = &mut env;
    let result = (|| -> Result<jobjectArray, String> {
        let installed = require_kagemusha_candidate_evidence_lab_installed_v4()
            .map_err(|_| "candidate-lab identity is unavailable".to_owned())?;
        let expected = build_kagemusha_candidate_evidence_lab_accepted_identity_v4(
            &installed.candidate,
            installed.candidate_sha256,
            installed.manifest_sha256,
        )
        .map_err(|_| "candidate-lab identity failed revalidation".to_owned())?;
        if expected != installed.accepted_identity
            || expected.production_capability_observed
            || !expected.source_repo_dirty
            || expected.artifacts.len() != KAGEMUSHA_RECURSIVE_SPEND_ARTIFACT_COUNT_V4
        {
            return Err("candidate-lab identity changed after installation".to_owned());
        }
        let mut fields = Vec::with_capacity(49);
        fields.extend([
            expected.candidate_record_sha256.to_vec(),
            expected.candidate_manifest_sha256.to_vec(),
            vec![u8::from(expected.production_capability_observed)],
            expected.native_accepted_inventory_sha256.to_vec(),
            expected.generation.into_bytes(),
            expected.source_commit.into_bytes(),
            expected.source_tree_sha256.to_vec(),
            vec![u8::from(expected.source_repo_dirty)],
            expected.bridge_abi_version.to_string().into_bytes(),
        ]);
        for artifact in expected.artifacts {
            fields.extend([
                artifact.role.into_bytes(),
                artifact.framed_size_bytes.to_string().into_bytes(),
                artifact.framed_sha256.to_vec(),
                artifact.payload_size_bytes.to_string().into_bytes(),
                artifact.payload_sha256.to_vec(),
            ]);
        }
        if fields.len() != 49 {
            return Err("candidate-lab identity projection has the wrong arity".to_owned());
        }
        java_kagemusha_arrays(env, &fields)
    })();
    java_result_or_throw(env, result, throw_java_illegal_state, std::ptr::null_mut())
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeArtifactSetUninstallV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, candidate_sha256: JByteArray<'_>,] => {
    let env = &mut env;
    let result = (|| -> Result<(), String> {
        let digest = read_java_byte_array_bounded(
            env,
            &candidate_sha256,
            "candidateRecordSha256",
            KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4,
        )
        .filter(|digest| digest.len() == KAGEMUSHA_RECURSIVE_SPEND_SHA256_BYTES_V4)
        .ok_or_else(|| "candidateRecordSha256 must contain 32 bytes".to_owned())?;
        let status = unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_artifact_set_uninstall_v4(
                digest.as_ptr(),
                32,
            )
        };
        java_native_status(status, "candidate-lab uninstall")
    })();
    if let Err(message) = result {
        throw_java_illegal_state(env, message);
    }
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeValidateBranchV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, topup_provenance: JByteArray<'_>, membership_witness: JByteArray<'_>, opening: JByteArray<'_>, block_height: jlong,] -> jbyteArray => {
    java_native_kagemusha_candidate_lab_validate_branch_v4(
        &mut env,
        bundle,
        topup_provenance,
        membership_witness,
        opening,
        block_height,
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeBuildInitRequestV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, anchor: JByteArray<'_>, finality_proof: JByteArray<'_>, roster_artifact: JByteArray<'_>, opening: JByteArray<'_>, output_membership: JByteArray<'_>,] -> jbyteArray => {
    java_native_kagemusha_build_init_request_v4(
        &mut env,
        anchor,
        finality_proof,
        roster_artifact,
        opening,
        output_membership,
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    #[allow(clippy::too_many_arguments)]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeBuildAppendRequestV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundles: JObjectArray<'_>, topup_provenances: JObjectArray<'_>, openings: JObjectArray<'_>, membership_witnesses: JObjectArray<'_>, change_opening: JByteArray<'_>, output_membership: JByteArray<'_>, verifier_commitment: JByteArray<'_>, operation_id: JByteArray<'_>, block_height: jlong,] -> jbyteArray => {
    java_native_kagemusha_build_append_request_v4(
        &mut env,
        bundles,
        topup_provenances,
        openings,
        membership_witnesses,
        change_opening,
        output_membership,
        verifier_commitment,
        operation_id,
        block_height,
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    #[allow(clippy::too_many_arguments)]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeBuildDuplicateInputAppendRequestV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundles: JObjectArray<'_>, topup_provenances: JObjectArray<'_>, openings: JObjectArray<'_>, membership_witnesses: JObjectArray<'_>, change_opening: JByteArray<'_>, output_membership: JByteArray<'_>, verifier_commitment: JByteArray<'_>, operation_id: JByteArray<'_>, block_height: jlong,] -> jbyteArray => {
    java_native_kagemusha_build_append_request_with_policy_v4(
        &mut env,
        bundles,
        topup_provenances,
        openings,
        membership_witnesses,
        change_opening,
        output_membership,
        verifier_commitment,
        operation_id,
        block_height,
        true,
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    #[allow(clippy::too_many_arguments)]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeBuildVerifyRequestV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, recipient_request: JByteArray<'_>, topup_provenance: JByteArray<'_>, maximum_hops: jint, block_height: jlong, verified_at_ms: jlong,] -> jbyteArray => {
    java_native_kagemusha_build_verify_request_v4(
        &mut env,
        bundle,
        recipient_request,
        topup_provenance,
        maximum_hops,
        block_height,
        verified_at_ms,
        JavaKagemushaArtifactRegistryV4::CandidateEvidenceLab,
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    #[allow(clippy::too_many_arguments)]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeBuildRedeemRequestV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, bundle: JByteArray<'_>, topup_provenance: JByteArray<'_>, opening: JByteArray<'_>, membership_witness: JByteArray<'_>, recipient: JByteArray<'_>, chain_discriminant: jint, atomic_units: JByteArray<'_>, scale: jint, change_opening: JByteArray<'_>, change_output_membership: JByteArray<'_>, verifier_commitment: JByteArray<'_>, operation_id: JByteArray<'_>, block_height: jlong,] -> jbyteArray => {
    java_native_kagemusha_build_redeem_request_v4(
        &mut env,
        bundle,
        topup_provenance,
        opening,
        membership_witness,
        recipient,
        chain_discriminant,
        atomic_units,
        scale,
        change_opening,
        change_output_membership,
        verifier_commitment,
        operation_id,
        block_height,
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeInitV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>,] -> jbyteArray => {
    java_native_kagemusha_lifecycle_archive_v4(
        &mut env,
        request,
        "candidate-lab V4 init",
        KAGEMUSHA_INIT_LOCAL_MAX_V4,
        &mut |request_ptr, request_len, output, output_len| unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_init_v4(
                request_ptr,
                request_len,
                output,
                output_len,
            )
        },
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeAppendV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>, recipient_request: JByteArray<'_>, verified_at_ms: jlong,] -> jbyteArray => {
    java_native_kagemusha_candidate_lab_append_v4(
        &mut env,
        request,
        recipient_request,
        verified_at_ms,
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeVerifyV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>,] -> jbyteArray => {
    java_native_kagemusha_lifecycle_archive_v4(
        &mut env,
        request,
        "candidate-lab V4 verify",
        KAGEMUSHA_VERIFY_LOCAL_MAX_V4,
        &mut |request_ptr, request_len, output, output_len| unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_verify_v4(
                request_ptr,
                request_len,
                output,
                output_len,
            )
        },
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeRedeemV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, request: JByteArray<'_>,] -> jbyteArray => {
    java_native_kagemusha_lifecycle_archive_v4(
        &mut env,
        request,
        "candidate-lab V4 redeem",
        KAGEMUSHA_REDEEM_LOCAL_MAX_V4,
        &mut |request_ptr, request_len, output, output_len| unsafe {
            connect_norito_kagemusha_recursive_spend_candidate_lab_redeem_v4(
                request_ptr,
                request_len,
                output,
                output_len,
            )
        },
    )
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeProjectInitResultV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, result: JByteArray<'_>,] -> jobjectArray => {
    java_native_kagemusha_project_init_result_v4(&mut env, result)
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeProjectSplitResultV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, result: JByteArray<'_>,] -> jobjectArray => {
    java_native_kagemusha_project_split_result_v4(&mut env, result)
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeProjectVerifyResultV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, result: JByteArray<'_>,] -> jobjectArray => {
    java_native_kagemusha_project_verify_result_v4(&mut env, result)
}
}

jni_platform_export! {
    #[cfg(feature = "kagemusha-candidate-evidence-lab")]
    Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_KagemushaCandidateLabNative_nativeProjectRedeemResultV4 args [mut env: JNIEnv<'_>, _class: JClass<'_>, result: JByteArray<'_>,] -> jobjectArray => {
    java_native_kagemusha_candidate_lab_project_redeem_result_v4(&mut env, result)
}
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "cfg_tests/signed_transaction_fixture_tests.rs"]
mod signed_transaction_fixture_tests;

#[cfg(test)]
#[path = "cfg_tests/da_proof_summary_tests.rs"]
mod da_proof_summary_tests;

#[cfg(test)]
#[path = "cfg_tests/sorafs_tests.rs"]
mod sorafs_tests;
