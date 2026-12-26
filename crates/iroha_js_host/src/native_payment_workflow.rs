//! JavaScript ownership adapters over the Rust SDK's single native payment engine.
//!
//! No JavaScript status or decoded receipt can construct the opaque receipt below.
//! External handles check the concrete Rust TypeId on every extraction; no mutable
//! JavaScript prototype or untagged class receiver is a custody authority.
//! Submission, exact-carrier resumption and read-only recovery remain separate calls.
//! The receiver budget covers asynchronous proof and evidence snapshots. Synchronous
//! argument copies and verifier scratch have independent limits.

use std::{
    future::Future,
    num::{NonZeroU16, NonZeroU64, NonZeroUsize},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use iroha::{
    client::{
        AccountClient, Client, NativePaymentError, NativePaymentFullReturnRequest,
        NativePaymentObservationError, NativePaymentOperation, NativePaymentRecovery,
        NativePaymentRequest, NativePaymentReturnOperation, NativePaymentReturnRecovery,
        NativePaymentRunOptions, NativePaymentSession, NativeWorkerError, PaymentCreditStatus,
        PaymentInbox, PaymentReceiptVerificationError, VerifiedPaymentReceipt,
        VerifiedPaymentReturn, run_native_worker,
    },
    config::{self, Config, HttpTransportPolicy},
    secrecy::SecretString,
    workflow::{
        FileWorkflowStorage, WorkflowBytes, WorkflowBytesError, WorkflowProgressV1, WorkflowStorage,
    },
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{HashOf, KeyPair, PrivateKey};
use iroha_data_model::{
    NetworkId,
    account::address::{AccountAddress, ChainDiscriminantGuard},
    asset::AssetId,
    isi::SettleAtomic,
    sumeragi_finality::{
        FinalityReadError, MAX_SIGNED_GENESIS_BYTES_V1, SignedGenesisPinsV1, SumeragiFinalityProof,
        SumeragiFinalityVerifier, VerifiedSumeragiBlock, authenticate_signed_genesis_v1,
    },
    transaction::FeePaymentIntent,
};
use iroha_model_base::name::Name;
use napi::{
    Env,
    bindgen_prelude::{Buffer, External, FromNapiValue, PromiseRaw, TypeName, ValidateNapiValue},
};
use napi_derive::napi;
use norito::json;
use tokio::sync::{Semaphore, watch};
use zeroize::Zeroizing;

/// Owned bounded snapshot taken during argument extraction, before any later JavaScript getter.
/// Actual SharedArrayBuffer backing is refused before any slice read, even on raw binding calls.
/// The buffer is zeroized when its synchronous original owner is dropped.
pub struct PaymentInputBytes<const MAXIMUM: usize = MAX_RECEIVER_BYTES>(Zeroizing<Vec<u8>>);
/// Synchronous private-key snapshot bounded before native copying.
pub type PaymentKeyBytes = PaymentInputBytes<{ 16 * 1024 }>;
/// Caller-retained key for encrypted pending finality, separate from payment signing.
pub type PaymentFinalityKey = PaymentInputBytes<32>;
/// Synchronous signed-genesis snapshot bounded before native copying.
pub type PaymentGenesisBytes = PaymentInputBytes<MAX_SIGNED_GENESIS_BYTES_V1>;
impl<const MAXIMUM: usize> TypeName for PaymentInputBytes<MAXIMUM> {
    fn type_name() -> &'static str {
        "Uint8Array"
    }
    fn value_type() -> napi::ValueType {
        napi::ValueType::Object
    }
}
impl<const MAXIMUM: usize> ValidateNapiValue for PaymentInputBytes<MAXIMUM> {}
impl<const MAXIMUM: usize> FromNapiValue for PaymentInputBytes<MAXIMUM> {
    // This one checked N-API extraction is the sole raw-pointer boundary. Actual
    // non-shared backing and role-specific length are checked before the immediate
    // owned copy; no pointer/reference escapes and no JavaScript getter runs here.
    #[allow(unsafe_code)]
    unsafe fn from_napi_value(
        env: napi::sys::napi_env,
        value: napi::sys::napi_value,
    ) -> napi::Result<Self> {
        let mut kind = 0;
        let mut length = 0;
        let mut data = std::ptr::null_mut();
        let mut backing = std::ptr::null_mut();
        let mut offset = 0;
        // SAFETY: N-API supplies both live opaque values for this synchronous callback;
        // the API writes only these stack locals. No backing bytes are dereferenced.
        napi::check_status!(
            unsafe {
                napi::sys::napi_get_typedarray_info(
                    env,
                    value,
                    &mut kind,
                    &mut length,
                    &mut data,
                    &mut backing,
                    &mut offset,
                )
            },
            "payment input must be a Uint8Array"
        )?;
        if kind != napi::sys::TypedarrayType::uint8_array {
            return Err(invalid("payment input must be a Uint8Array"));
        }
        let mut ordinary = false;
        // SAFETY: `backing` was obtained from the same original typed array by N-API.
        // The intrinsic brand check does not execute a JavaScript `.buffer` getter.
        napi::check_status!(
            unsafe { napi::sys::napi_is_arraybuffer(env, backing, &mut ordinary) },
            "payment input backing cannot be inspected"
        )?;
        if !ordinary {
            return Err(invalid(
                "payment input cannot use SharedArrayBuffer backing",
            ));
        }
        // This first bounded snapshot is taken inside extraction, not after all argument
        // conversions: a later DTO getter may detach or mutate the original ArrayBuffer.
        // Each input role has its own exact finite ceiling before allocation/copy.
        if length == 0 || length > MAXIMUM || data.is_null() {
            return Err(invalid("payment input exceeds its bounded byte snapshot"));
        }
        let mut snapshot = Zeroizing::new(Vec::new());
        snapshot
            .try_reserve_exact(length)
            .map_err(|_| unavailable("payment input snapshot allocation refused"))?;
        // SAFETY: N-API returned this non-null u8 view and exact length. Actual shared
        // backing was refused; no JavaScript callback, property lookup or yield occurred
        // since the intrinsic extraction, so detachment cannot occur during this copy.
        let source = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) };
        snapshot.extend_from_slice(source);
        Ok(Self(snapshot))
    }
}
impl<const MAXIMUM: usize> PaymentInputBytes<MAXIMUM> {
    pub(crate) fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

const MAX_RECEIVER_BYTES: usize = 36 * 1024 * 1024;
const INPUT_JSON_MAX_BYTES: usize = 1024 * 1024;

fn invalid(message: &'static str) -> napi::Error {
    napi::Error::new(napi::Status::InvalidArg, message)
}

fn unavailable(message: &'static str) -> napi::Error {
    napi::Error::new(napi::Status::GenericFailure, message)
}

fn bounded_json<T: json::JsonDeserialize>(bytes: &str) -> napi::Result<T> {
    if bytes.is_empty() || bytes.len() > INPUT_JSON_MAX_BYTES {
        return Err(invalid("payment JSON must contain 1..=1048576 bytes"));
    }
    json::from_str(bytes).map_err(|_| invalid("invalid native payment JSON"))
}

/// Runtime-only signer, immutable endpoint and independently selected storage custody.
///
/// The bridge never writes these credentials. The caller owns and clears its input
/// key bytes. Rust retains the decoded key only for this session and its operations.
#[napi(object, object_to_js = false)]
pub struct JsNativePaymentSessionOptionsV1 {
    /// Independently selected genesis-derived network literal.
    pub network_id: String,
    /// Exact business chain label.
    pub chain_id: String,
    /// Exact canonical I105 authority.
    pub authority: String,
    /// I105 formatting discriminant; distinct from the signed network identity.
    pub account_chain_discriminant: u16,
    /// Explicit Torii API root; credentials never follow a subsequent rebind.
    pub torii_url: String,
    /// Existing supported Iroha signing algorithm label.
    pub signing_algorithm: String,
    /// Borrowed runtime-only software key bytes, never a journal field.
    pub private_key: PaymentKeyBytes,
    /// Explicit listener credential, when required.
    pub api_token: Option<String>,
    /// Owner-private durable workflow directory.
    pub journals: String,
    /// Owner-private pending-payment finality directory, selected independently.
    pub finality_checkpoints: String,
    /// Dedicated caller-retained encryption key for pending finality, supplied on every reopen.
    pub finality_key: PaymentFinalityKey,
    /// Bounded warm verified-prefix retention; at least three decisions.
    pub retained_decisions: u32,
}

fn original_pins(source: &str) -> napi::Result<SignedGenesisPinsV1> {
    NativePaymentSession::parse_genesis_pins(source.as_bytes()).map_err(|err| {
        if err.is_decode_resource_limit() {
            unavailable("payment genesis pin decoding exceeded local resources")
        } else {
            invalid("invalid payment genesis pins")
        }
    })
}

/// Native-owned session carried only in a TypeId-checked External handle.
pub struct JsNativePaymentSessionV1 {
    account: AccountClient,
    session: NativePaymentSession,
    storage: Arc<dyn WorkflowStorage>,
    finality_root: std::path::PathBuf,
    finality_key: Zeroizing<[u8; 32]>,
    discriminant: u16,
}

/// Authenticate exact signed genesis against caller-selected pins, then bind durable storage.
///
/// Pins must be provisioned independently of peer responses. This does not submit a
/// payment. Restart supplies the same originals and directories to this function.
fn open_session_original(
    options: JsNativePaymentSessionOptionsV1,
    signed_genesis_wire: PaymentGenesisBytes,
    independent_pins_json: String,
) -> napi::Result<JsNativePaymentSessionV1> {
    if signed_genesis_wire.is_empty() || signed_genesis_wire.len() > MAX_SIGNED_GENESIS_BYTES_V1 {
        return Err(invalid(
            "signed genesis exceeds the canonical genesis bound",
        ));
    }
    if options.retained_decisions < 3 {
        return Err(invalid(
            "payment session requires at least three retained decisions",
        ));
    }
    let supplied_key = NativePaymentSession::check_finality_key(
        options.finality_key.as_ref(),
        options.private_key.as_ref(),
    )
    .map_err(|_| invalid("pending finality requires a dedicated nonzero 32-byte key"))?;
    let finality_key = Zeroizing::new(*supplied_key);
    if options.account_chain_discriminant == 0 {
        return Err(invalid("account chain discriminant must be nonzero"));
    }
    if options.chain_id.len() > 1024
        || options.authority.len() > 16384
        || options.torii_url.len() > 8192
        || options.signing_algorithm.len() > 64
        || options.private_key.is_empty()
        || options.private_key.len() > 16384
        || options.journals.is_empty()
        || options.journals.len() > 4096
        || options.finality_checkpoints.is_empty()
        || options.finality_checkpoints.len() > 4096
        || options
            .api_token
            .as_ref()
            .is_some_and(|token| token.len() > 65536)
    {
        return Err(invalid(
            "payment context exceeds its bounded native input contract",
        ));
    }
    if AccountAddress::i105_discriminant(&options.authority).ok()
        != Some(options.account_chain_discriminant)
    {
        return Err(invalid(
            "payment authority differs from the selected account discriminant",
        ));
    }
    let _guard = ChainDiscriminantGuard::enter(options.account_chain_discriminant);
    let pins = original_pins(&independent_pins_json)?;
    let network: NetworkId = options
        .network_id
        .parse()
        .map_err(|_| invalid("invalid payment network"))?;
    if network.to_string() != options.network_id
        || network != pins.network_id
        || options.chain_id != pins.chain_id
    {
        return Err(invalid("payment account and original trust pins differ"));
    }
    let genesis = authenticate_signed_genesis_v1(signed_genesis_wire.as_ref(), &pins)
        .map_err(|_| invalid("signed genesis does not authenticate under the independent pins"))?;
    let verifier = SumeragiFinalityVerifier::new(
        genesis.block(),
        &pins.chain_id,
        genesis.validators().to_vec(),
    )
    .map_err(|_| invalid("invalid payment finality seed"))?;
    let session = NativePaymentSession::new(
        verifier,
        NonZeroUsize::new(options.retained_decisions as usize).expect("checked nonzero"),
    )
    .map_err(|_| invalid("native payment requires authenticated Global genesis"))?;
    let key = PrivateKey::from_bytes(
        options
            .signing_algorithm
            .parse()
            .map_err(|_| invalid("invalid signing algorithm"))?,
        options.private_key.as_ref(),
    )
    .map_err(|_| invalid("invalid software signing key"))?;
    let key_pair =
        KeyPair::from_private_key(key).map_err(|_| invalid("invalid software signing key"))?;
    let account = crate::parse_account_id(&options.authority, "payment authority")?;
    let configuration = Config {
        chain: options
            .chain_id
            .parse()
            .map_err(|_| invalid("invalid chain label"))?,
        network_id: network,
        account,
        account_chain_discriminant: options.account_chain_discriminant,
        key_pair,
        basic_auth: None,
        api_token: options.api_token.map(SecretString::new),
        torii_api_url: options
            .torii_url
            .parse()
            .map_err(|_| invalid("invalid Torii endpoint"))?,
        http_transport_policy: HttpTransportPolicy::Ordinary,
        torii_request_timeout: config::DEFAULT_TORII_REQUEST_TIMEOUT,
        transaction_ttl: config::DEFAULT_TRANSACTION_TIME_TO_LIVE,
        transaction_status_timeout: config::DEFAULT_TRANSACTION_STATUS_TIMEOUT,
        transaction_add_nonce: config::DEFAULT_TRANSACTION_NONCE,
        sorafs_alias_cache: config::AliasCache::default().into_policy(),
        sorafs_anonymity_policy: Default::default(),
        sorafs_rollout_phase: Default::default(),
    };
    let account = Client::builder(configuration)
        .build()
        .map_err(|_| invalid("invalid immutable payment client binding"))?
        .account_client()
        .map_err(|_| invalid("payment key does not control the selected account"))?;
    let storage: Arc<dyn WorkflowStorage> = Arc::new(
        FileWorkflowStorage::open_or_create(&options.journals)
            .map_err(|_| unavailable("payment journal custody is unavailable"))?,
    );
    Ok(JsNativePaymentSessionV1 {
        account,
        session,
        storage,
        finality_root: options.finality_checkpoints.into(),
        finality_key,
        discriminant: options.account_chain_discriminant,
    })
}

/// Opaque operation retains the exact native engine and original account, trust and finality custody.
pub struct JsNativePaymentOperationV1 {
    operation: PaymentOperation,
    discriminant: u16,
}

#[derive(Clone)]
enum PaymentOperation {
    Payment(Arc<NativePaymentOperation>),
    FullReturn(Arc<NativePaymentReturnOperation>),
}
impl PaymentOperation {
    fn id(&self) -> iroha::workflow::WorkflowId {
        match self {
            Self::Payment(value) => value.id(),
            Self::FullReturn(value) => value.id(),
        }
    }
}

fn return_constructor_error(original: NativePaymentError) -> napi::Error {
    match original {
        NativePaymentError::InvalidRequest(_) => {
            invalid("invalid original receipt, signer, trust or exact return terms")
        }
        _ => unavailable("native return preparation is locally unavailable"),
    }
}

fn return_expiry(value: &str) -> napi::Result<NonZeroU64> {
    if value.is_empty()
        || value.len() > 20
        || value.starts_with('0')
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid(
            "return expiry must be a canonical positive u64 decimal string",
        ));
    }
    value
        .parse::<u64>()
        .ok()
        .and_then(NonZeroU64::new)
        .ok_or_else(|| invalid("return expiry exceeds u64"))
}

impl JsNativePaymentSessionV1 {
    /// Bind exact independently retained terms and fee authorization; performs no paid action.
    pub fn payment(
        &self,
        intent_json: String,
        fee_payment_json: String,
    ) -> napi::Result<JsNativePaymentOperationV1> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        let intent: SettleAtomic = bounded_json(&intent_json)?;
        let fee: FeePaymentIntent = bounded_json(&fee_payment_json)?;
        let request = NativePaymentRequest::new(intent, fee)
            .map_err(|_| invalid("unsupported native payment terms or fees"))?;
        let finality = request
            .open_finality(&self.finality_root, &self.finality_key)
            .map_err(|_| unavailable("pending payment finality custody is unavailable"))?;
        let operation = self
            .account
            .native_payment_with_session(
                request,
                self.storage.clone(),
                finality,
                self.session.clone(),
            )
            .map_err(|error| match error {
                NativePaymentError::InvalidRequest(_) => {
                    invalid("payment does not match its account or trust root")
                }
                _ => unavailable("native payment preparation is locally unavailable"),
            })?;
        Ok(JsNativePaymentOperationV1 {
            operation: PaymentOperation::Payment(Arc::new(operation)),
            discriminant: self.discriminant,
        })
    }
}

impl JsNativePaymentSessionV1 {
    /// Derive a full return from the original successful receipt; no signing or dispatch occurs.
    pub fn full_return(
        &self,
        original: &JsVerifiedPaymentReceiptV1,
        expiry_height: String,
        fee_payment_json: String,
    ) -> napi::Result<JsNativePaymentOperationV1> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        let request = NativePaymentFullReturnRequest::new(
            original.receipt.as_ref().clone(),
            return_expiry(&expiry_height)?,
            bounded_json(&fee_payment_json)?,
        )
        .map_err(return_constructor_error)?;
        let finality = request
            .open_finality(&self.finality_root, &self.finality_key)
            .map_err(|_| unavailable("pending return finality custody is unavailable"))?;
        let operation = self
            .account
            .native_payment_return_with_session(
                request,
                self.storage.clone(),
                finality,
                self.session.clone(),
            )
            .map_err(return_constructor_error)?;
        Ok(JsNativePaymentOperationV1 {
            operation: PaymentOperation::FullReturn(Arc::new(operation)),
            discriminant: self.discriminant,
        })
    }
}

/// Per-call observation policy; none of these values alters ledger validity.
#[derive(Clone, Copy)]
#[napi(object)]
pub struct JsNativePaymentRunOptionsV1 {
    /// Observation timeout in milliseconds, greater than zero.
    pub observation_timeout_ms: u32,
    /// Committed-outcome poll interval in milliseconds, greater than zero.
    pub poll_interval_ms: u32,
    /// Cumulative full proof reads for this call; retained progress survives exhaustion.
    pub max_finality_proof_reads: u16,
    /// Explicitly allow retransmission of identical journalled bytes after exact-absence verification.
    pub retransmit_identical_bytes: bool,
    /// Explicitly allow a new paid attempt only through submit after authenticated rejection.
    pub retry_rejected_step: bool,
}

fn run_options(input: JsNativePaymentRunOptionsV1) -> napi::Result<NativePaymentRunOptions> {
    if input.observation_timeout_ms == 0 || input.poll_interval_ms == 0 {
        return Err(invalid(
            "payment observation timeout and poll interval must be nonzero",
        ));
    }
    let mut options = NativePaymentRunOptions::default();
    options.max_finality_proof_reads = NonZeroU16::new(input.max_finality_proof_reads)
        .ok_or_else(|| invalid("payment proof read allowance must be nonzero"))?;
    options.workflow.observation_timeout =
        Duration::from_millis(u64::from(input.observation_timeout_ms));
    options.workflow.poll_interval = Duration::from_millis(u64::from(input.poll_interval_ms));
    options.workflow.retransmit_identical_bytes = input.retransmit_identical_bytes;
    options.workflow.retry_rejected_step = input.retry_rejected_step;
    Ok(options)
}

#[derive(Clone, Copy)]
enum Action {
    Submit,
    Resume,
    Recover,
}
enum PaymentRecovery {
    Payment(NativePaymentRecovery),
    FullReturn(NativePaymentReturnRecovery),
}
type PaymentFuture =
    Pin<Box<dyn Future<Output = Result<PaymentRecovery, NativePaymentError>> + Send>>;

/// One cancellable invocation. Cancelling observation never cancels a ledger effect.
pub struct JsNativePaymentCallV1 {
    future: Mutex<Option<PaymentFuture>>,
    cancellation: watch::Sender<bool>,
    discriminant: u16,
}

fn new_call(
    operation: PaymentOperation,
    action: Action,
    options: NativePaymentRunOptions,
    discriminant: u16,
) -> JsNativePaymentCallV1 {
    let future = Box::pin(async move {
        Ok(match operation {
            PaymentOperation::Payment(operation) => {
                let settled = match action {
                    Action::Submit => operation.submit(&options).await?,
                    Action::Resume => operation.resume(&options).await?,
                    Action::Recover => {
                        return operation
                            .recover(&options)
                            .await
                            .map(PaymentRecovery::Payment);
                    }
                };
                PaymentRecovery::Payment(NativePaymentRecovery {
                    carrier: Some(settled.carrier),
                    receipt: Some(settled.receipt),
                })
            }
            PaymentOperation::FullReturn(operation) => {
                let settled = match action {
                    Action::Submit => operation.submit(&options).await?,
                    Action::Resume => operation.resume(&options).await?,
                    Action::Recover => {
                        return operation
                            .recover(&options)
                            .await
                            .map(PaymentRecovery::FullReturn);
                    }
                };
                PaymentRecovery::FullReturn(NativePaymentReturnRecovery {
                    carrier: Some(settled.carrier),
                    receipt: Some(settled.receipt),
                })
            }
        })
    });
    JsNativePaymentCallV1 {
        future: Mutex::new(Some(future)),
        cancellation: watch::channel(false).0,
        discriminant,
    }
}

impl JsNativePaymentOperationV1 {
    /// Stable workflow identity, to retain and compare when reopening exact original terms.
    pub fn workflow_id(&self) -> String {
        self.operation.id().to_hex()
    }
    /// Exact native-derived return terms for review; absent for ordinary payments.
    pub fn return_terms_json(&self) -> napi::Result<Option<String>> {
        let PaymentOperation::FullReturn(operation) = &self.operation else {
            return Ok(None);
        };
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        let request = operation.request();
        let intent = json::to_value(request.payment().intent())
            .map_err(|_| unavailable("return intent projection failed"))?;
        let fee_payment = json::to_value(request.payment().fee_payment())
            .map_err(|_| unavailable("return fee projection failed"))?;
        let link = json::to_value(request.link())
            .map_err(|_| unavailable("return link projection failed"))?;
        json::to_json(
            &norito::json!({ "intent": intent, "fee_payment": fee_payment, "link": link }),
        )
        .map(Some)
        .map_err(|_| unavailable("return terms projection failed"))
    }
    /// Authorize one paid attempt under the independently retained exact fee intent.
    pub fn submit(
        &self,
        options: JsNativePaymentRunOptionsV1,
    ) -> napi::Result<JsNativePaymentCallV1> {
        Ok(new_call(
            self.operation.clone(),
            Action::Submit,
            run_options(options)?,
            self.discriminant,
        ))
    }
    /// Resume only the existing exact signed carrier; never sign a replacement.
    pub fn resume(
        &self,
        options: JsNativePaymentRunOptionsV1,
    ) -> napi::Result<JsNativePaymentCallV1> {
        if options.retry_rejected_step {
            return Err(invalid(
                "resume cannot authorize a replacement paid carrier",
            ));
        }
        Ok(new_call(
            self.operation.clone(),
            Action::Resume,
            run_options(options)?,
            self.discriminant,
        ))
    }
    /// Authenticate the original result without signing or dispatching any carrier.
    pub fn recover(
        &self,
        options: JsNativePaymentRunOptionsV1,
    ) -> napi::Result<JsNativePaymentCallV1> {
        if options.retry_rejected_step || options.retransmit_identical_bytes {
            return Err(invalid(
                "read-only recovery cannot authorize signing or retransmission",
            ));
        }
        Ok(new_call(
            self.operation.clone(),
            Action::Recover,
            run_options(options)?,
            self.discriminant,
        ))
    }
}

async fn wait_call(
    future: PaymentFuture,
    mut cancellation: watch::Receiver<bool>,
) -> napi::Result<Result<PaymentRecovery, NativePaymentError>> {
    tokio::select! {
        biased;
        _ = cancellation.wait_for(|cancelled| *cancelled) => Err(unavailable("payment observation cancelled; recover the original journal to establish its outcome")),
        outcome = future => Ok(outcome),
    }
}

async fn wait_owned_call(
    future: PaymentFuture,
    cancellation_owner: watch::Sender<bool>,
) -> napi::Result<Result<PaymentRecovery, NativePaymentError>> {
    let result = wait_call(future, cancellation_owner.subscribe()).await;
    drop(cancellation_owner);
    result
}

impl JsNativePaymentCallV1 {
    /// Drop only this invocation's future. Published journals and in-flight monetary effects survive.
    pub fn cancel(&self) {
        self.cancellation.send_replace(true);
    }
    /// Start this invocation exactly once and resolve with native-owned evidence or failure.
    pub fn wait<'a>(
        &self,
        env: &'a Env,
    ) -> napi::Result<PromiseRaw<'a, External<JsNativePaymentOutcomeV1>>> {
        let future = self
            .future
            .lock()
            .map_err(|_| unavailable("payment invocation lock is poisoned"))?
            .take()
            .ok_or_else(|| invalid("payment invocation has already been awaited"))?;
        let cancellation_owner = self.cancellation.clone();
        let discriminant = self.discriminant;
        env.spawn_future(async move {
            // The awaited future owns its channel even if JavaScript collects the call handle.
            // Only an explicit true value cancels this invocation; handle collection is inert.
            let result = wait_owned_call(future, cancellation_owner).await?;
            Ok(External::new(outcome(result, discriminant)))
        })
    }
}

/// Outcome of one native call. Carrier progress alone never supplies a receipt capability.
pub struct JsNativePaymentOutcomeV1 {
    linked_return: Option<Arc<VerifiedPaymentReturn>>,
    receipt: Option<Arc<VerifiedPaymentReceipt>>,
    carrier: Option<WorkflowProgressV1>,
    failure: Option<NativePaymentError>,
    discriminant: u16,
}

fn outcome(
    result: Result<PaymentRecovery, NativePaymentError>,
    discriminant: u16,
) -> JsNativePaymentOutcomeV1 {
    match result {
        Ok(PaymentRecovery::Payment(value)) => JsNativePaymentOutcomeV1 {
            linked_return: None,
            receipt: value.receipt.map(Arc::new),
            carrier: value.carrier,
            failure: None,
            discriminant,
        },
        Ok(PaymentRecovery::FullReturn(value)) => {
            let linked_return = value.receipt.map(Arc::new);
            JsNativePaymentOutcomeV1 {
                receipt: linked_return
                    .as_ref()
                    .map(|linked| Arc::new(linked.reverse().clone())),
                linked_return,
                carrier: value.carrier,
                failure: None,
                discriminant,
            }
        }
        Err(error) => JsNativePaymentOutcomeV1 {
            linked_return: None,
            receipt: None,
            carrier: None,
            failure: Some(error),
            discriminant,
        },
    }
}

fn original_progress(value: &JsNativePaymentOutcomeV1) -> Option<&WorkflowProgressV1> {
    match value.failure.as_ref() {
        None => value.carrier.as_ref(),
        Some(
            NativePaymentError::NewAttemptAuthorizationRequired { progress }
            | NativePaymentError::Observation { progress, .. }
            | NativePaymentError::Unresolved { progress },
        ) => progress.as_deref(),
        Some(NativePaymentError::Workflow(error)) => error.progress.as_deref(),
        Some(NativePaymentError::InvalidRequest(_)) => None,
    }
}

impl JsNativePaymentOutcomeV1 {
    /// Opaque native receipt, present only after successful execution and exact terms are verified.
    pub fn receipt(&self) -> Option<JsVerifiedPaymentReceiptV1> {
        self.receipt
            .as_ref()
            .map(|receipt| JsVerifiedPaymentReceiptV1 {
                receipt: receipt.clone(),
                discriminant: self.discriminant,
            })
    }
    /// Informational journal progress, distinct from verified business settlement.
    pub fn carrier_json(&self) -> napi::Result<Option<String>> {
        original_progress(self)
            .map(|progress| {
                json::to_json(&progress.to_json())
                    .map_err(|_| unavailable("payment progress projection failed"))
            })
            .transpose()
    }
    /// Closed failure category; the original typed Rust error remains owned by this result.
    pub fn failure_kind(&self) -> Option<&'static str> {
        Some(match self.failure.as_ref()? {
            NativePaymentError::NewAttemptAuthorizationRequired { .. } => {
                "new_attempt_authorization_required"
            }
            NativePaymentError::InvalidRequest(_) => "invalid_request",
            NativePaymentError::Workflow(_) => "workflow",
            NativePaymentError::Observation { .. } => "observation",
            NativePaymentError::Unresolved { .. } => "unresolved",
        })
    }
    /// Safe closed source category; raw URLs, response bodies and credentials are never rendered.
    pub fn failure_reason(&self) -> Option<&'static str> {
        let NativePaymentError::Observation { cause, .. } = self.failure.as_ref()? else {
            return self.failure_kind();
        };
        Some(match cause.as_ref() {
            NativePaymentObservationError::FinalityCustody(_) => "finality_custody",
            NativePaymentObservationError::Custody(_) => "workflow_custody",
            NativePaymentObservationError::Synchronization => "synchronization",
            NativePaymentObservationError::Capacity => "capacity",
            NativePaymentObservationError::Query(_) => "query",
            NativePaymentObservationError::Transport(_) => "transport",
            NativePaymentObservationError::Finality(_) => "finality",
            NativePaymentObservationError::Execution(_) => "execution",
            NativePaymentObservationError::Receipt(_) => "receipt",
            NativePaymentObservationError::Encoding(_) => "encoding",
            NativePaymentObservationError::ReadBudgetExhausted => "proof_read_budget_exhausted",
            NativePaymentObservationError::CandidateMismatch => "candidate_mismatch",
            NativePaymentObservationError::FeeAuthorizationMismatch => "fee_authorization_mismatch",
            NativePaymentObservationError::CompletionMismatch => "completion_mismatch",
            NativePaymentObservationError::Worker(_) => "worker",
        })
    }
}

/// Original native verification of the exact full return relationship.
pub struct JsVerifiedPaymentReturnV1 {
    original: Arc<VerifiedPaymentReturn>,
    discriminant: u16,
}
impl JsVerifiedPaymentReturnV1 {
    fn receipt(&self, original: bool) -> JsVerifiedPaymentReceiptV1 {
        let receipt = if original {
            self.original.original()
        } else {
            self.original.reverse()
        };
        JsVerifiedPaymentReceiptV1 {
            receipt: Arc::new(receipt.clone()),
            discriminant: self.discriminant,
        }
    }
    fn link_json(&self) -> napi::Result<String> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        json::to_json(self.original.link())
            .map_err(|_| unavailable("return link projection failed"))
    }
}
fn verify_full_return_original(
    original: &JsVerifiedPaymentReceiptV1,
    reverse: &JsVerifiedPaymentReceiptV1,
    expiry_height: String,
    fee_payment_json: String,
) -> napi::Result<JsNativePaymentOutcomeV1> {
    let _guard = ChainDiscriminantGuard::enter(original.discriminant);
    let expiry = return_expiry(&expiry_height)?;
    let fee = bounded_json(&fee_payment_json)?;
    // Keep the actual native failure inside the opaque outcome, including local refusal.
    let result =
        NativePaymentFullReturnRequest::new(original.receipt.as_ref().clone(), expiry, fee)
            .and_then(|request| request.verify_return(reverse.receipt.as_ref().clone()))
            .map(|receipt| {
                PaymentRecovery::FullReturn(NativePaymentReturnRecovery {
                    receipt: Some(receipt),
                    carrier: None,
                })
            });
    Ok(outcome(result, original.discriminant))
}

/// Successful receipt capability. No constructor accepts JSON, raw bytes or a status.
pub struct JsVerifiedPaymentReceiptV1 {
    receipt: Arc<VerifiedPaymentReceipt>,
    discriminant: u16,
}

impl JsVerifiedPaymentReceiptV1 {
    /// Successful exact signed transaction hash.
    pub fn transaction_hash(&self) -> String {
        self.receipt.transaction_hash().to_string()
    }
    /// Exact successful principal, destination, reference and settlement identity projection.
    /// Exporting this JSON does not export the capability to credit a customer.
    pub fn settlement_json(&self) -> napi::Result<String> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        json::to_json(self.receipt.settlement())
            .map_err(|_| unavailable("payment receipt projection failed"))
    }
    /// Authenticated fee outcome; null means authenticated absence, not a fabricated zero.
    pub fn fee_json(&self) -> napi::Result<Option<String>> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        self.receipt
            .nexus_fee_receipt()
            .map(json::to_json)
            .transpose()
            .map_err(|_| unavailable("payment fee projection failed"))
    }
    /// Canonical evidence for external storage; decoding it never restores a verified capability.
    pub fn evidence_norito(&self) -> napi::Result<Buffer> {
        norito::encode_canonical(self.receipt.evidence())
            .map(Buffer::from)
            .map_err(|_| unavailable("payment evidence encoding failed"))
    }
}

/// Receiver-owned durable uniqueness ledger and notification outbox.
pub struct JsPaymentInboxV1 {
    inbox: PaymentInbox,
    discriminant: u16,
}

/// Open a dedicated receiver-owned inbox.
fn open_inbox_original(
    path: String,
    account_chain_discriminant: u16,
) -> napi::Result<JsPaymentInboxV1> {
    if path.is_empty() || path.len() > 4096 || account_chain_discriminant == 0 {
        return Err(invalid(
            "inbox requires a directory and account discriminant",
        ));
    }
    let storage = FileWorkflowStorage::open_or_create(path)
        .map_err(|_| unavailable("payment inbox custody is unavailable"))?;
    let inbox = PaymentInbox::new(Arc::new(storage))
        .map_err(|_| unavailable("payment inbox is not durable"))?;
    Ok(JsPaymentInboxV1 {
        inbox,
        discriminant: account_chain_discriminant,
    })
}

fn mapping(customer: &str, destination: &str) -> napi::Result<(Name, AssetId)> {
    Ok((
        customer
            .parse()
            .map_err(|_| invalid("invalid bank customer identity"))?,
        destination
            .parse()
            .map_err(|_| invalid("invalid bank-selected destination asset"))?,
    ))
}

struct ReceiptVerifierState {
    verifier: SumeragiFinalityVerifier,
    latest: Option<VerifiedSumeragiBlock>,
}

/// Receiver-only proof verifier with independent genesis and exact expected payment terms.
/// No payer credentials or writable payment journal are required.
pub struct JsNativePaymentReceiptVerifierV1 {
    pool: AllocationBudget,
    worker: Arc<Semaphore>,
    state: Arc<Mutex<ReceiptVerifierState>>,
    intent: Arc<SettleAtomic>,
    expected_transaction: Option<HashOf<iroha_data_model::transaction::SignedTransaction>>,
    discriminant: u16,
}

/// Open a receiver-only verifier. Feed consecutive native finality proofs through the payment.
fn open_receiver_original(
    signed_genesis_wire: PaymentGenesisBytes,
    independent_pins_json: String,
    expected_intent_json: String,
    expected_transaction_hash: Option<String>,
    account_chain_discriminant: u16,
    allocation_budget_bytes: u32,
) -> napi::Result<JsNativePaymentReceiptVerifierV1> {
    if allocation_budget_bytes == 0
        || account_chain_discriminant == 0
        || signed_genesis_wire.is_empty()
        || signed_genesis_wire.len() > MAX_SIGNED_GENESIS_BYTES_V1
    {
        return Err(invalid(
            "receiver verification requires bounded genesis and positive byte pool/discriminant",
        ));
    }
    let _guard = ChainDiscriminantGuard::enter(account_chain_discriminant);
    let pins = original_pins(&independent_pins_json)?;
    let intent: SettleAtomic = bounded_json(&expected_intent_json)?;
    intent
        .validate()
        .map_err(|_| invalid("invalid independently expected payment intent"))?;
    if intent.network_id != pins.network_id {
        return Err(invalid(
            "receiver payment intent differs from independent genesis network",
        ));
    }
    let genesis =
        authenticate_signed_genesis_v1(signed_genesis_wire.as_ref(), &pins).map_err(|_| {
            invalid("receiver signed genesis does not authenticate under independent pins")
        })?;
    let mut verifier = SumeragiFinalityVerifier::new(
        genesis.block(),
        &pins.chain_id,
        genesis.validators().to_vec(),
    )
    .map_err(|_| invalid("invalid receiver finality seed"))?;
    if verifier.root_scope() != iroha_data_model::block::consensus::SumeragiRootScope::Global {
        return Err(invalid("native payment receipt requires Global finality"));
    }
    verifier.retain_recent_decisions(3);
    let expected_transaction = expected_transaction_hash
        .map(|hash| {
            hash.parse()
                .map_err(|_| invalid("invalid independently expected transaction hash"))
        })
        .transpose()?;
    Ok(JsNativePaymentReceiptVerifierV1 {
        pool: AllocationBudget::new(allocation_budget_bytes as usize),
        worker: Arc::new(Semaphore::new(1)),
        state: Arc::new(Mutex::new(ReceiptVerifierState {
            verifier,
            latest: None,
        })),
        intent: Arc::new(intent),
        expected_transaction,
        discriminant: account_chain_discriminant,
    })
}

// Every failure retains its original Rust owner through the opaque native outcome.
// Diagnostic projections are closed categories; credentials, paths and source strings
// never become JavaScript errors. A local refusal does not invalidate the prefix.
#[derive(Debug)]
enum ReceiverFailure {
    Finality(FinalityReadError),
    Receipt(PaymentReceiptVerificationError),
    Bytes(WorkflowBytesError),
    Worker(NativeWorkerError),
    Busy,
    NoAuthenticatedBlock,
    Poisoned,
}
impl ReceiverFailure {
    fn kind(&self) -> &'static str {
        match self {
            Self::Finality(
                FinalityReadError::DecodeResource(_)
                | FinalityReadError::ScratchLimit(_)
                | FinalityReadError::Allocator(_),
            ) => "local_unavailable",
            Self::Finality(_) => "finality_rejected",
            // Encoding refusal cannot establish that a payment is invalid.
            Self::Receipt(PaymentReceiptVerificationError::IntentEncoding(_)) => {
                "local_unavailable"
            }
            Self::Receipt(_) => "receipt_verification_failed",
            Self::Bytes(original) => {
                let _ = original;
                "local_unavailable"
            }
            Self::Worker(original) => {
                let _ = original;
                "local_unavailable"
            }
            Self::NoAuthenticatedBlock => "no_authenticated_block",
            Self::Busy | Self::Poisoned => "local_unavailable",
        }
    }
}

/// Original receiver attempt, carried only by a TypeId-checked native handle.
/// A failed attempt cannot yield a successful receipt capability.
pub struct JsNativePaymentReceiverOutcomeV1 {
    receipt: Option<JsVerifiedPaymentReceiptV1>,
    failure: Option<Box<ReceiverFailure>>,
}
impl JsNativePaymentReceiverOutcomeV1 {
    fn from_result(result: Result<Option<JsVerifiedPaymentReceiptV1>, ReceiverFailure>) -> Self {
        match result {
            Ok(receipt) => Self {
                receipt,
                failure: None,
            },
            Err(failure) => Self {
                receipt: None,
                failure: Some(Box::new(failure)),
            },
        }
    }
    fn failure_kind(&self) -> Option<String> {
        self.failure.as_ref().map(|failure| failure.kind().into())
    }
    fn receipt(&self) -> Option<JsVerifiedPaymentReceiptV1> {
        self.receipt
            .as_ref()
            .map(|receipt| JsVerifiedPaymentReceiptV1 {
                receipt: receipt.receipt.clone(),
                discriminant: receipt.discriminant,
            })
    }
}

fn verify_next_original(
    state: &mut ReceiptVerifierState,
    wire: &[u8],
) -> Result<(), ReceiverFailure> {
    let proof: SumeragiFinalityProof =
        norito::core::classify_decode_attempt(|| norito::decode_canonical(wire))
            .map_err(FinalityReadError::from)
            .map_err(ReceiverFailure::Finality)?;
    state.latest = Some(
        state
            .verifier
            .verify(&proof)
            .map_err(ReceiverFailure::Finality)?,
    );
    state.verifier.retain_recent_decisions(3);
    Ok(())
}

fn verify_receipt_original(
    state: &ReceiptVerifierState,
    intent: &SettleAtomic,
    expected: Option<HashOf<iroha_data_model::transaction::SignedTransaction>>,
    wire: &[u8],
    discriminant: u16,
) -> Result<JsVerifiedPaymentReceiptV1, ReceiverFailure> {
    let block = state
        .latest
        .as_ref()
        .ok_or(ReceiverFailure::NoAuthenticatedBlock)?;
    let evidence = norito::core::classify_decode_attempt(|| norito::decode_canonical(wire))
        .map_err(FinalityReadError::from)
        .map_err(ReceiverFailure::Finality)?;
    let receipt = match expected {
        Some(hash) => {
            VerifiedPaymentReceipt::verify(block, intent.network_id, hash, intent, evidence)
        }
        None => {
            VerifiedPaymentReceipt::verify_recovered(block, intent.network_id, intent, evidence)
        }
    }
    .map_err(ReceiverFailure::Receipt)?;
    Ok(JsVerifiedPaymentReceiptV1 {
        receipt: Arc::new(receipt),
        discriminant,
    })
}

enum ReceiverAction {
    Advance,
    Receipt,
}

impl JsNativePaymentReceiptVerifierV1 {
    // Acquire before yielding. A second call cannot queue behind or race the original
    // verifier, and dropping a waiter keeps worker custody until native thread exit.
    fn verification(
        &self,
        wire: PaymentInputBytes,
        action: ReceiverAction,
    ) -> impl Future<Output = JsNativePaymentReceiverOutcomeV1> + Send + use<> {
        let admission = self
            .worker
            .clone()
            .try_acquire_owned()
            .map_err(|_| ReceiverFailure::Busy)
            .and_then(|permit| {
                WorkflowBytes::copy_from(wire.as_ref(), MAX_RECEIVER_BYTES, &self.pool)
                    .map(|snapshot| (permit, snapshot))
                    .map_err(ReceiverFailure::Bytes)
            });
        let state = self.state.clone();
        let intent = self.intent.clone();
        let expected = self.expected_transaction;
        let discriminant = self.discriminant;
        async move {
            let result = match admission {
                Err(original) => Err(original),
                Ok((permit, snapshot)) => {
                    match run_native_worker(permit, snapshot.clone(), move || {
                        let _guard = ChainDiscriminantGuard::enter(discriminant);
                        let mut state = state.lock().map_err(|_| ReceiverFailure::Poisoned)?;
                        match action {
                            ReceiverAction::Advance => {
                                verify_next_original(&mut state, &snapshot).map(|()| None)
                            }
                            ReceiverAction::Receipt => verify_receipt_original(
                                &state,
                                &intent,
                                expected,
                                &snapshot,
                                discriminant,
                            )
                            .map(Some),
                        }
                    })
                    .await
                    {
                        Ok((result, _)) => result,
                        Err(original) => Err(ReceiverFailure::Worker(original)),
                    }
                }
            };
            JsNativePaymentReceiverOutcomeV1::from_result(result)
        }
    }
}

impl JsPaymentInboxV1 {
    /// Atomically record one immutable customer-credit entry and its pending notification.
    /// A separate non-idempotent balance increment would violate this contract.
    pub fn credit(
        &self,
        receipt: &JsVerifiedPaymentReceiptV1,
        customer: String,
        destination: String,
    ) -> napi::Result<String> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        let (customer, destination) = mapping(&customer, &destination)?;
        match self
            .inbox
            .credit(&receipt.receipt, &customer, &destination)
            .map_err(|_| unavailable("payment inbox refused the receipt or customer mapping"))?
        {
            PaymentCreditStatus::Recorded => Ok("recorded".into()),
            PaymentCreditStatus::AlreadyRecorded {
                notification_pending: true,
            } => Ok("already_recorded_notification_pending".into()),
            PaymentCreditStatus::AlreadyRecorded {
                notification_pending: false,
            } => Ok("already_recorded_notification_acknowledged".into()),
        }
    }
    /// Return the pending canonical notification under the same verified identity and mapping.
    pub fn pending_notification_norito(
        &self,
        receipt: &JsVerifiedPaymentReceiptV1,
        customer: String,
        destination: String,
    ) -> napi::Result<Option<Buffer>> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        let (customer, destination) = mapping(&customer, &destination)?;
        self.inbox
            .pending_notification(&receipt.receipt, &customer, &destination)
            .map_err(|_| unavailable("payment inbox notification refused"))?
            .as_ref()
            .map(norito::encode_canonical)
            .transpose()
            .map(|bytes| bytes.map(Buffer::from))
            .map_err(|_| unavailable("payment inbox notification encoding failed"))
    }
    /// Acknowledge delivery under the existing network/settlement idempotency key.
    pub fn acknowledge_notification(
        &self,
        receipt: &JsVerifiedPaymentReceiptV1,
        customer: String,
        destination: String,
    ) -> napi::Result<()> {
        let _guard = ChainDiscriminantGuard::enter(self.discriminant);
        let (customer, destination) = mapping(&customer, &destination)?;
        self.inbox
            .acknowledge_notification(&receipt.receipt, &customer, &destination)
            .map_err(|_| unavailable("payment inbox acknowledgement refused"))
    }
}

// The locked N-API class receiver conversion is untagged. Every new payment
// capability instead uses External<T>, whose original converter checks TypeId
// before borrowing T. Public JavaScript wrappers retain these externals privately.

/// Open the native session under its independently selected signer and genesis pins.
#[napi]
pub fn open_native_payment_session_v1(
    options: JsNativePaymentSessionOptionsV1,
    signed_genesis_wire: PaymentGenesisBytes,
    independent_pins_json: String,
) -> napi::Result<External<JsNativePaymentSessionV1>> {
    open_session_original(options, signed_genesis_wire, independent_pins_json).map(External::new)
}
/// Bind exact terms and fees without authorizing a paid action.
#[napi]
pub fn native_payment_create_v1(
    session: &External<JsNativePaymentSessionV1>,
    intent_json: String,
    fee_payment_json: String,
) -> napi::Result<External<JsNativePaymentOperationV1>> {
    session
        .payment(intent_json, fee_payment_json)
        .map(External::new)
}
/// Return the original workflow identity.
#[napi]
pub fn native_payment_workflow_id_v1(operation: &External<JsNativePaymentOperationV1>) -> String {
    operation.workflow_id()
}
/// Explicitly authorize submission through the existing Rust owner.
#[napi]
pub fn native_payment_submit_v1(
    operation: &External<JsNativePaymentOperationV1>,
    options: JsNativePaymentRunOptionsV1,
) -> napi::Result<External<JsNativePaymentCallV1>> {
    operation.submit(options).map(External::new)
}
/// Resume the retained exact signed carrier, never a replacement.
#[napi]
pub fn native_payment_resume_v1(
    operation: &External<JsNativePaymentOperationV1>,
    options: JsNativePaymentRunOptionsV1,
) -> napi::Result<External<JsNativePaymentCallV1>> {
    operation.resume(options).map(External::new)
}
/// Perform read-only authenticated outcome recovery.
#[napi]
pub fn native_payment_recover_v1(
    operation: &External<JsNativePaymentOperationV1>,
    options: JsNativePaymentRunOptionsV1,
) -> napi::Result<External<JsNativePaymentCallV1>> {
    operation.recover(options).map(External::new)
}
/// Cancel only this call's observation future.
#[napi]
pub fn native_payment_call_cancel_v1(call: &External<JsNativePaymentCallV1>) {
    call.cancel();
}
/// Await exactly one invocation, retaining all original native owners.
#[napi]
pub fn native_payment_call_wait_v1<'a>(
    env: &'a Env,
    call: &External<JsNativePaymentCallV1>,
) -> napi::Result<PromiseRaw<'a, External<JsNativePaymentOutcomeV1>>> {
    call.wait(env)
}
/// Project a verified receipt as another opaque native capability.
#[napi]
pub fn native_payment_outcome_receipt_v1(
    outcome: &External<JsNativePaymentOutcomeV1>,
) -> Option<External<JsVerifiedPaymentReceiptV1>> {
    outcome.receipt().map(External::new)
}
/// Project informational original carrier progress.
#[napi]
pub fn native_payment_outcome_carrier_json_v1(
    outcome: &External<JsNativePaymentOutcomeV1>,
) -> napi::Result<Option<String>> {
    outcome.carrier_json()
}
/// Return the closed original failure category.
#[napi]
pub fn native_payment_outcome_failure_kind_v1(
    outcome: &External<JsNativePaymentOutcomeV1>,
) -> Option<&'static str> {
    outcome.failure_kind()
}
/// Return the safe closed source category without rendering credentials or response bodies.
#[napi]
pub fn native_payment_outcome_failure_reason_v1(
    outcome: &External<JsNativePaymentOutcomeV1>,
) -> Option<&'static str> {
    outcome.failure_reason()
}
/// Return the exact successful transaction identity.
#[napi]
pub fn native_payment_receipt_transaction_hash_v1(
    receipt: &External<JsVerifiedPaymentReceiptV1>,
) -> String {
    receipt.transaction_hash()
}
/// Project complete verified settlement terms as informational JSON.
#[napi]
pub fn native_payment_receipt_settlement_json_v1(
    receipt: &External<JsVerifiedPaymentReceiptV1>,
) -> napi::Result<String> {
    receipt.settlement_json()
}
/// Project the authenticated fee outcome or its authenticated absence.
#[napi]
pub fn native_payment_receipt_fee_json_v1(
    receipt: &External<JsVerifiedPaymentReceiptV1>,
) -> napi::Result<Option<String>> {
    receipt.fee_json()
}
/// Export original execution evidence without serializing verification authority.
#[napi]
pub fn native_payment_receipt_evidence_norito_v1(
    receipt: &External<JsVerifiedPaymentReceiptV1>,
) -> napi::Result<Buffer> {
    receipt.evidence_norito()
}
/// Open a durable receiver-owned inbox.
#[napi]
pub fn open_payment_inbox_v1(
    path: String,
    account_chain_discriminant: u16,
) -> napi::Result<External<JsPaymentInboxV1>> {
    open_inbox_original(path, account_chain_discriminant).map(External::new)
}
/// Atomically record exactly one native-verified customer credit and notification.
#[napi]
pub fn native_payment_inbox_credit_v1(
    inbox: &External<JsPaymentInboxV1>,
    receipt: &External<JsVerifiedPaymentReceiptV1>,
    customer: String,
    destination: String,
) -> napi::Result<String> {
    inbox.credit(receipt, customer, destination)
}
/// Read the pending notification under the same verified identity and bank mapping.
#[napi]
pub fn native_payment_inbox_notification_v1(
    inbox: &External<JsPaymentInboxV1>,
    receipt: &External<JsVerifiedPaymentReceiptV1>,
    customer: String,
    destination: String,
) -> napi::Result<Option<Buffer>> {
    inbox.pending_notification_norito(receipt, customer, destination)
}
/// Acknowledge notification delivery without changing the credit entry.
#[napi]
pub fn native_payment_inbox_acknowledge_v1(
    inbox: &External<JsPaymentInboxV1>,
    receipt: &External<JsVerifiedPaymentReceiptV1>,
    customer: String,
    destination: String,
) -> napi::Result<()> {
    inbox.acknowledge_notification(receipt, customer, destination)
}
/// Open independent receiver verification without any payer credential.
#[napi]
pub fn open_native_payment_receipt_verifier_v1(
    signed_genesis_wire: PaymentGenesisBytes,
    independent_pins_json: String,
    expected_intent_json: String,
    expected_transaction_hash: Option<String>,
    account_chain_discriminant: u16,
    allocation_budget_bytes: u32,
) -> napi::Result<External<JsNativePaymentReceiptVerifierV1>> {
    open_receiver_original(
        signed_genesis_wire,
        independent_pins_json,
        expected_intent_json,
        expected_transaction_hash,
        account_chain_discriminant,
        allocation_budget_bytes,
    )
    .map(External::new)
}
/// Authenticate the next exact consecutive original proof.
#[napi]
pub fn native_payment_receiver_verify_next_v1<'a>(
    env: &'a Env,
    verifier: &External<JsNativePaymentReceiptVerifierV1>,
    proof_norito: PaymentInputBytes,
) -> napi::Result<PromiseRaw<'a, External<JsNativePaymentReceiverOutcomeV1>>> {
    let task = verifier.verification(proof_norito, ReceiverAction::Advance);
    env.spawn_future(async move { Ok(External::new(task.await)) })
}
/// Grant a receipt only for independently authenticated successful execution and exact terms.
#[napi]
pub fn native_payment_receiver_receipt_v1<'a>(
    env: &'a Env,
    verifier: &External<JsNativePaymentReceiptVerifierV1>,
    evidence_norito: PaymentInputBytes,
) -> napi::Result<PromiseRaw<'a, External<JsNativePaymentReceiverOutcomeV1>>> {
    let task = verifier.verification(evidence_norito, ReceiverAction::Receipt);
    env.spawn_future(async move { Ok(External::new(task.await)) })
}

/// Read a closed receiver failure category while retaining its original source owner.
#[napi]
pub fn native_payment_receiver_outcome_failure_kind_v1(
    outcome: &External<JsNativePaymentReceiverOutcomeV1>,
) -> Option<String> {
    outcome.failure_kind()
}
/// Extract a receipt only after successful original receiver verification.
#[napi]
pub fn native_payment_receiver_outcome_receipt_v1(
    outcome: &External<JsNativePaymentReceiverOutcomeV1>,
) -> Option<External<JsVerifiedPaymentReceiptV1>> {
    outcome.receipt().map(External::new)
}

#[cfg(test)]
mod tests;

/// Derive an original linked full return under the selected reverse payer.
#[napi]
pub fn native_payment_full_return_create_v1(
    session: &External<JsNativePaymentSessionV1>,
    original: &External<JsVerifiedPaymentReceiptV1>,
    expiry_height: String,
    fee_payment_json: String,
) -> napi::Result<External<JsNativePaymentOperationV1>> {
    session
        .full_return(original, expiry_height, fee_payment_json)
        .map(External::new)
}
/// Review canonical terms before authorizing a return; ordinary payment returns absence.
#[napi]
pub fn native_payment_return_terms_json_v1(
    operation: &External<JsNativePaymentOperationV1>,
) -> napi::Result<Option<String>> {
    operation.return_terms_json()
}
/// Obtain the linked capability only after original Rust verification succeeds.
#[napi]
pub fn native_payment_outcome_linked_return_v1(
    outcome: &External<JsNativePaymentOutcomeV1>,
) -> Option<External<JsVerifiedPaymentReturnV1>> {
    outcome.linked_return.as_ref().map(|original| {
        External::new(JsVerifiedPaymentReturnV1 {
            original: original.clone(),
            discriminant: outcome.discriminant,
        })
    })
}
/// Independently check two already verified receipts against exact authorized return terms.
#[napi]
pub fn native_payment_full_return_verify_v1(
    original: &External<JsVerifiedPaymentReceiptV1>,
    reverse: &External<JsVerifiedPaymentReceiptV1>,
    expiry_height: String,
    fee_payment_json: String,
) -> napi::Result<External<JsNativePaymentOutcomeV1>> {
    verify_full_return_original(original, reverse, expiry_height, fee_payment_json)
        .map(External::new)
}
/// Obtain the unchanged original successful receipt.
#[napi]
pub fn native_payment_linked_return_original_v1(
    linked: &External<JsVerifiedPaymentReturnV1>,
) -> External<JsVerifiedPaymentReceiptV1> {
    External::new(linked.receipt(true))
}
/// Obtain the successful reverse receipt and its separate fee outcome.
#[napi]
pub fn native_payment_linked_return_reverse_v1(
    linked: &External<JsVerifiedPaymentReturnV1>,
) -> External<JsVerifiedPaymentReceiptV1> {
    External::new(linked.receipt(false))
}
/// Informational signed link projection; it cannot construct either receipt capability.
#[napi]
pub fn native_payment_linked_return_link_json_v1(
    linked: &External<JsVerifiedPaymentReturnV1>,
) -> napi::Result<String> {
    linked.link_json()
}
