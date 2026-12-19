//! Explicit mobile session construction over the Rust SDK's existing payment owners.
//! No configuration is loaded from the environment and no credentials enter a journal.

use std::{num::NonZeroUsize, sync::Arc};

use iroha::{
    client::{
        AccountClient, Client, NativePaymentError, NativePaymentFullReturnRequest,
        NativePaymentOperation, NativePaymentRequest, NativePaymentReturnOperation,
        NativePaymentSession,
    },
    config::{self, Config, HttpTransportPolicy},
    secrecy::SecretString,
    workflow::{FileWorkflowStorage, WorkflowStorage},
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{KeyPair, PrivateKey};
use iroha_data_model::{
    NetworkId,
    account::{
        AccountId,
        address::{AccountAddress, ChainDiscriminantGuard},
    },
    isi::SettleAtomic,
    sumeragi_finality::{
        MAX_SIGNED_GENESIS_BYTES_V1, SignedGenesisPinsV1, SumeragiFinalityVerifier,
        authenticate_signed_genesis_v1,
    },
    transaction::FeePaymentIntent,
};
use norito::json;

use super::runtime::WaitBudget;

/// Constructor refusal before any paid operation is published. Source strings are never emitted.
#[derive(Debug)]
pub(crate) enum ContextError {
    Invalid,
    Unavailable,
    Json(json::Error),
    Account(iroha_data_model::account::AccountIdParseError),
    Finality(Box<iroha_data_model::sumeragi_finality::FinalityReadError>),
    Payment(Box<NativePaymentError>),
}
pub(super) type Result<T> = std::result::Result<T, ContextError>;

/// Native owns one original signer, trust seed and finite storage/concurrency custody.
pub(super) struct Session {
    pub(super) account: AccountClient,
    pub(super) session: NativePaymentSession,
    finality_root: std::path::PathBuf,
    finality_key: zeroize::Zeroizing<[u8; 32]>,
    pub(super) storage: Arc<dyn WorkflowStorage>,
    pub(super) pool: AllocationBudget,
    pub(super) waits: Arc<WaitBudget>,
    pub(super) blocking_workers: NonZeroUsize,
    pub(super) discriminant: u16,
}
/// Immutable exact paid terms; the native SDK alone owns workflow phases and signed carriers.
pub(super) struct Operation {
    pub(super) original: OperationKind,
    pub(super) session: Arc<Session>,
}

/// One original workflow owner, selected once during construction.
#[derive(Clone)]
pub(super) enum OperationKind {
    Payment(Arc<NativePaymentOperation>),
    FullReturn(Arc<NativePaymentReturnOperation>),
}
impl OperationKind {
    pub(super) fn id(&self) -> iroha::workflow::WorkflowId {
        match self {
            Self::Payment(value) => value.id(),
            Self::FullReturn(value) => value.id(),
        }
    }
}
#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct SessionConfig {
    network_id: NetworkId,
    chain_id: String,
    authority: String,
    account_chain_discriminant: u16,
    torii_url: String,
    signing_algorithm: String,
    journals: String,
    finality_checkpoints: String,
    allocation_budget_bytes: u32,
    retained_decisions: u32,
    max_accepted_calls: u16,
    max_blocking_workers: u16,
}

pub(super) fn bounded_json<T: json::JsonDeserialize>(bytes: &[u8]) -> Result<T> {
    if bytes.is_empty() || bytes.len() > 1024 * 1024 {
        return Err(ContextError::Invalid);
    }
    json::from_slice(bytes).map_err(ContextError::Json)
}
pub(super) fn original_pins(bytes: &[u8]) -> Result<SignedGenesisPinsV1> {
    NativePaymentSession::parse_genesis_pins(bytes).map_err(ContextError::Json)
}

/// Authenticate independently supplied trust and bind explicit runtime-only software custody.
/// C/JNI adapters must take bounded owned snapshots before calling this function.
pub(super) fn open(
    config: &[u8],
    genesis_wire: &[u8],
    pins: &[u8],
    key: &[u8],
    token: &[u8],
    finality_key: &[u8],
) -> Result<Arc<Session>> {
    let finality_key = NativePaymentSession::check_finality_key(finality_key, key)
        .map_err(|_| ContextError::Invalid)?;
    let settings: SessionConfig = bounded_json(config)?;
    if genesis_wire.is_empty()
        || genesis_wire.len() > MAX_SIGNED_GENESIS_BYTES_V1
        || settings.journals.is_empty()
        || settings.finality_checkpoints.is_empty()
        || key.is_empty()
        || key.len() > 16 * 1024
        || token.len() > 65536
        || settings.chain_id.is_empty()
        || settings.chain_id.len() > 1024
        || settings.authority.len() > 16384
        || settings.torii_url.len() > 8192
        || settings.signing_algorithm.len() > 64
        || settings.journals.len() > 4096
        || settings.finality_checkpoints.len() > 4096
        || settings.account_chain_discriminant == 0
        || settings.allocation_budget_bytes == 0
        || settings.retained_decisions < 3
        || !(1..=64).contains(&settings.max_accepted_calls)
        || !(1..=8).contains(&settings.max_blocking_workers)
    {
        return Err(ContextError::Invalid);
    }
    if AccountAddress::i105_discriminant(&settings.authority).ok()
        != Some(settings.account_chain_discriminant)
    {
        return Err(ContextError::Invalid);
    }
    let _guard = ChainDiscriminantGuard::enter(settings.account_chain_discriminant);
    let pins = original_pins(pins)?;
    if settings.network_id != pins.network_id || settings.chain_id != pins.chain_id {
        return Err(ContextError::Invalid);
    }
    let genesis = authenticate_signed_genesis_v1(genesis_wire, &pins)
        .map_err(|original| ContextError::Finality(Box::new(original)))?;
    let verifier = SumeragiFinalityVerifier::new(
        genesis.block(),
        &pins.chain_id,
        genesis.validators().to_vec(),
    )
    .map_err(|_| ContextError::Invalid)?;
    let key = PrivateKey::from_bytes(
        settings
            .signing_algorithm
            .parse()
            .map_err(|_| ContextError::Invalid)?,
        key,
    )
    .map_err(|_| ContextError::Invalid)?;
    let key_pair = KeyPair::from_private_key(key).map_err(|_| ContextError::Invalid)?;
    let account = AccountId::parse_encoded(&settings.authority).map_err(ContextError::Account)?;
    let token = if token.is_empty() {
        None
    } else {
        Some(SecretString::new(
            std::str::from_utf8(token)
                .map_err(|_| ContextError::Invalid)?
                .to_owned(),
        ))
    };
    let config = Config {
        chain: settings
            .chain_id
            .parse()
            .map_err(|_| ContextError::Invalid)?,
        network_id: settings.network_id,
        account,
        account_chain_discriminant: settings.account_chain_discriminant,
        key_pair,
        basic_auth: None,
        api_token: token,
        torii_api_url: settings
            .torii_url
            .parse()
            .map_err(|_| ContextError::Invalid)?,
        http_transport_policy: HttpTransportPolicy::Ordinary,
        torii_request_timeout: config::DEFAULT_TORII_REQUEST_TIMEOUT,
        transaction_ttl: config::DEFAULT_TRANSACTION_TIME_TO_LIVE,
        transaction_status_timeout: config::DEFAULT_TRANSACTION_STATUS_TIMEOUT,
        transaction_add_nonce: config::DEFAULT_TRANSACTION_NONCE,
        sorafs_alias_cache: config::AliasCache::default().into_policy(),
        sorafs_anonymity_policy: Default::default(),
        sorafs_rollout_phase: Default::default(),
    };
    let account = Client::builder(config)
        .build()
        .map_err(|_| ContextError::Invalid)?
        .account_client()
        .map_err(|_| ContextError::Invalid)?;
    let pool = AllocationBudget::new(settings.allocation_budget_bytes as usize);
    let storage: Arc<dyn WorkflowStorage> = Arc::new(
        FileWorkflowStorage::open_or_create(&settings.journals)
            .map_err(|_| ContextError::Unavailable)?,
    );
    let session = NativePaymentSession::new(
        verifier,
        NonZeroUsize::new(settings.retained_decisions as usize).expect("checked positive"),
    )
    .map_err(|_| ContextError::Invalid)?;
    Ok(Arc::new(Session {
        account,
        session,
        storage,
        finality_root: settings.finality_checkpoints.into(),
        finality_key: zeroize::Zeroizing::new(*finality_key),
        pool,
        waits: WaitBudget::new(
            NonZeroUsize::new(settings.max_accepted_calls as usize).expect("checked positive"),
        ),
        blocking_workers: NonZeroUsize::new(settings.max_blocking_workers as usize)
            .expect("checked positive"),
        discriminant: settings.account_chain_discriminant,
    }))
}

pub(super) fn payment(session: Arc<Session>, intent: &[u8], fees: &[u8]) -> Result<Arc<Operation>> {
    let _guard = ChainDiscriminantGuard::enter(session.discriminant);
    let intent: SettleAtomic = bounded_json(intent)?;
    let fees: FeePaymentIntent = bounded_json(fees)?;
    let request = NativePaymentRequest::new(intent, fees).map_err(|_| ContextError::Invalid)?;
    let finality = request
        .open_finality(&session.finality_root, &session.finality_key)
        .map_err(|_| ContextError::Unavailable)?;
    let original = session
        .account
        .native_payment_with_session(
            request,
            session.storage.clone(),
            finality,
            session.session.clone(),
        )
        .map_err(|_| ContextError::Invalid)?;
    Ok(Arc::new(Operation {
        original: OperationKind::Payment(Arc::new(original)),
        session,
    }))
}

pub(super) fn expiry(bytes: &[u8]) -> Result<std::num::NonZeroU64> {
    if bytes.is_empty()
        || bytes.len() > 20
        || bytes[0] == b'0'
        || !bytes.iter().all(u8::is_ascii_digit)
    {
        return Err(ContextError::Invalid);
    }
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .and_then(std::num::NonZeroU64::new)
        .ok_or(ContextError::Invalid)
}

pub(super) fn full_return_request(
    original: &super::outcomes::Receipt,
    expiry_height: &[u8],
    fees: &[u8],
) -> Result<NativePaymentFullReturnRequest> {
    let _guard = ChainDiscriminantGuard::enter(original.discriminant);
    NativePaymentFullReturnRequest::new(
        (*original.original).clone(),
        expiry(expiry_height)?,
        bounded_json(fees)?,
    )
    .map_err(|original| ContextError::Payment(Box::new(original)))
}

pub(super) fn full_return(
    session: Arc<Session>,
    original: &super::outcomes::Receipt,
    expiry: &[u8],
    fees: &[u8],
) -> Result<Arc<Operation>> {
    let request = full_return_request(original, expiry, fees)?;
    let finality = request
        .open_finality(&session.finality_root, &session.finality_key)
        .map_err(|_| ContextError::Unavailable)?;
    let operation = session
        .account
        .native_payment_return_with_session(
            request,
            session.storage.clone(),
            finality,
            session.session.clone(),
        )
        .map_err(|original| ContextError::Payment(Box::new(original)))?;
    Ok(Arc::new(Operation {
        original: OperationKind::FullReturn(Arc::new(operation)),
        session,
    }))
}

#[cfg(test)]
mod tests;
