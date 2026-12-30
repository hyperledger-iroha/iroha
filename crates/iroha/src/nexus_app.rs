//! App-developer facade for the SORA Nexus Connect transfer flow.
//!
//! The facade keeps the existing low-level Connect, transaction, Torii, and
//! pipeline APIs intact. SDK applications can use this module to build a
//! canonical transfer payload, request a wallet signature, finalize the signed
//! transaction, submit it, and optionally wait for exact global, state-resolved `Applied` status.
use crate::{
    blocking::Client,
    client::{FeeQuoteRequest, TransactionWaitOptions, TransactionWaitOutcome},
};
use iroha_crypto::{Algorithm, PublicKey};
use iroha_data_model::{
    account::SignerKeyError,
    prelude::{AccountId, AssetId, NetworkId, Quantity, Transfer},
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder, TransactionPayload},
};
use iroha_model_base::chain::ChainId;
use iroha_model_base::metadata::Metadata;
use std::{num::NonZeroU32, time::Duration};
use thiserror::Error;
use url::Url;
/// Errors surfaced by [`NexusAppClient`].
#[derive(Debug, Error)]
pub enum NexusAppError {
    /// Connect transport is not configured for this client instance.
    #[error("nexus app connect transport is not configured")]
    ConnectTransportUnavailable,
    /// The requested signature algorithm is not supported by the V1 facade.
    #[error("unsupported signature algorithm `{algorithm}`")]
    UnsupportedSignatureAlgorithm {
        /// Algorithm label returned by a wallet or account key.
        algorithm: String,
    },
    /// The approved account did not expose a single account signing key.
    #[error("approved account cannot provide a single account signing public key")]
    MissingSigningPublicKey,
    /// The selected signing public key is malformed.
    #[error("signing public key is malformed")]
    MalformedSigningPublicKey {
        /// Underlying compact-key parse error.
        #[source]
        source: iroha_crypto::error::ParseError,
    },
    /// No authority was supplied in the input, config, or approved Connect session.
    #[error("transfer authority is required before building a transfer draft")]
    MissingAuthority,
    /// A supplied or asserted signing public key does not match the transaction authority.
    #[error("signing public key does not match the transaction authority")]
    SigningPublicKeyMismatch,
    /// Wallet signature was malformed.
    #[error("wallet signature is malformed: {0}")]
    InvalidSignature(String),
    /// Signed transaction verification failed before submission.
    #[error("signed transaction verification failed: {0}")]
    SignatureVerification(String),
    /// Torii returned a transaction hash that does not match the local signed transaction.
    #[error("submitted transaction hash mismatch: local `{local}`, submitted `{submitted}`")]
    TransactionHashMismatch {
        /// Hash computed locally from the signed transaction.
        local: String,
        /// Hash returned by Torii or a submitter implementation.
        submitted: String,
    },
    /// Torii submit failed.
    #[error("transaction submit failed: {0}")]
    Submit(String),
    /// Torii fee quoting failed or changed a signature-bound selection.
    #[error("transaction fee quote failed: {0}")]
    FeeQuote(String),
    /// The exact unsigned transaction payload could not be constructed.
    #[error("transaction payload build failed: {0}")]
    TransactionBuild(String),
    /// Pipeline status wait failed.
    #[error("transaction status wait failed: {0}")]
    StatusWait(String),
}
impl NexusAppError {
    /// Stable machine-readable error code shared across SDK facades.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::ConnectTransportUnavailable => "connect_transport_unavailable",
            Self::UnsupportedSignatureAlgorithm { .. } => "unsupported_signature_algorithm",
            Self::MissingSigningPublicKey => "missing_signing_public_key",
            Self::MalformedSigningPublicKey { .. } => "malformed_signing_public_key",
            Self::MissingAuthority => "missing_authority",
            Self::SigningPublicKeyMismatch => "approval_account_mismatch",
            Self::InvalidSignature(_) | Self::SignatureVerification(_) => "invalid_signature",
            Self::TransactionHashMismatch { .. } => "transaction_hash_mismatch",
            Self::Submit(_) => "submit_failed",
            Self::FeeQuote(_) => "fee_quote_failed",
            Self::TransactionBuild(_) => "transaction_build_failed",
            Self::StatusWait(_) => "status_wait_failed",
        }
    }
}
/// Static configuration for a Nexus app facade instance.
#[derive(Debug, Clone)]
pub struct NexusAppConfig {
    /// Human-readable chain label used by Connect previews.
    pub chain_id: ChainId,
    /// Exact genesis-header-derived domain signed into transfer transactions.
    pub network_id: NetworkId,
    /// Optional default transaction authority.
    pub authority: Option<AccountId>,
    /// Optional Torii/Connect base URL used by transport implementations.
    pub torii_url: Option<Url>,
    /// Optional node hint embedded in wallet launch URIs.
    pub node: Option<String>,
    /// Optional app display name sent in Connect open frames.
    pub app_name: Option<String>,
    /// Public key required for standalone transfer drafts. Wallet transfers may
    /// instead use the key supplied during Connect approval.
    pub signing_public_key: Option<PublicKey>,
}
impl NexusAppConfig {
    /// Construct config with the display label and exact transaction network.
    #[must_use]
    pub fn new(chain_id: ChainId, network_id: NetworkId) -> Self {
        Self {
            chain_id,
            network_id,
            authority: None,
            torii_url: None,
            node: None,
            app_name: None,
            signing_public_key: None,
        }
    }
}
/// Options for creating a Connect session.
#[derive(Debug, Clone, Default)]
pub struct NexusConnectOptions {
    /// Optional deterministic session id. Transport implementations may generate one when omitted.
    pub sid: Option<String>,
    /// Optional node hint overriding [`NexusAppConfig::node`].
    pub node: Option<String>,
}
/// Registered Connect session plus wallet launch metadata.
#[derive(Debug, Clone)]
pub struct NexusConnectSession {
    /// Session id.
    pub sid: String,
    /// Wallet deeplink URI.
    pub wallet_launch_uri: String,
    /// App deeplink URI, when returned by Torii.
    pub app_launch_uri: Option<String>,
    /// App role token.
    pub token_app: Option<String>,
    /// Wallet role token.
    pub token_wallet: Option<String>,
    /// Management token for session deletion/status.
    pub token_management: Option<String>,
    /// Relay token used by Connect approval verification.
    pub token_relay: Option<String>,
    /// Account approved by the wallet after [`NexusAppClient::await_approval`].
    pub approved_account: Option<AccountId>,
    /// account signing public key resolved from the approval or explicit override.
    pub signing_public_key: Option<PublicKey>,
}
/// Account approved by a wallet Connect session.
#[derive(Debug, Clone)]
pub struct NexusApprovedAccount {
    /// Approved account id.
    pub account_id: AccountId,
    /// Resolved account signing public key.
    pub signing_public_key: PublicKey,
}
/// Asset quantity transfer input covered by V1.
#[derive(Debug, Clone)]
pub struct NexusTransferInput {
    /// Source asset holding id.
    pub source_asset_id: AssetId,
    /// Quantity to transfer.
    pub quantity: Quantity,
    /// Destination account id.
    pub destination_account_id: AccountId,
    /// Transaction authority. When omitted, the facade uses config/session authority.
    pub authority: Option<AccountId>,
    /// Transaction metadata.
    pub metadata: Metadata,
    /// Exact authority or sponsor-program selection and executable gas bound to quote.
    pub fee_payment: FeePaymentIntent,
    /// Optional deterministic creation timestamp.
    pub creation_time_ms: Option<u64>,
    /// Optional transaction TTL.
    pub ttl: Option<Duration>,
    /// Optional transaction nonce.
    pub nonce: Option<NonZeroU32>,
}
/// Canonical draft returned by [`NexusAppClient::build_transfer_draft`].
#[derive(Debug, Clone)]
pub struct NexusTransferDraft {
    /// Source transfer input after default authority resolution.
    pub input: NexusTransferInput,
    /// Canonical signable transaction.
    pub signable: NexusSignableTransaction,
}
/// Canonical transaction payload that can be signed by a wallet.
#[derive(Debug, Clone)]
pub struct NexusSignableTransaction {
    builder: TransactionBuilder,
    /// Canonical `TransactionPayload` bytes.
    pub payload_bytes: Vec<u8>,
    /// Hex-encoded Iroha payload prehash signed by the wallet.
    pub payload_hash_hex: String,
    /// Transaction authority.
    pub authority: AccountId,
    /// Signing algorithm requested from the wallet.
    pub signature_algorithm: Algorithm,
    /// Expected signing public key, when known.
    pub signing_public_key: Option<PublicKey>,
}
/// Wallet signature response.
#[derive(Debug, Clone)]
pub struct NexusWalletSignature {
    /// Signature algorithm used by the wallet.
    pub algorithm: Algorithm,
    /// Raw signature bytes.
    pub signature: Vec<u8>,
}
/// Options for finalization and Torii submission.
#[derive(Debug, Clone, Copy, Default)]
pub struct NexusFinalizeOptions {
    /// Fixed-Applied wait timing. When omitted, the transaction is submitted without polling.
    /// Both durations must be positive and the timeout must fit a monotonic deadline.
    pub wait: Option<TransactionWaitOptions>,
}
impl NexusFinalizeOptions {
    fn validate(self) -> Result<(), NexusAppError> {
        if let Some(wait) = self.wait {
            // A standalone zero-timeout wait never reads status. Do not send a transaction
            // when its requested confirmation is already impossible.
            if wait.timeout.is_zero() {
                return Err(NexusAppError::StatusWait(
                    "submit-and-wait timeout must be greater than zero".to_owned(),
                ));
            }
            wait.checked_deadline(std::time::Instant::now())
                .map_err(|err| NexusAppError::StatusWait(err.to_string()))?;
        }
        Ok(())
    }
}
/// Receipt returned after finalization and Torii submission.
#[derive(Debug, Clone)]
pub struct NexusTransferReceipt {
    /// Final signed transaction submitted to Torii.
    pub signed_transaction: SignedTransaction,
    /// Hex-encoded signed transaction hash.
    pub signed_transaction_hash_hex: String,
    /// Optional globally resolved `Applied` pipeline outcome.
    pub status: Option<TransactionWaitOutcome>,
}
/// Connect transport required by the facade.
pub trait NexusConnectTransport {
    /// Register a Connect session and return launch metadata.
    ///
    /// # Errors
    /// Returns an error if the transport is unavailable or cannot register the Connect session.
    fn start_connect(
        &self,
        config: &NexusAppConfig,
        options: NexusConnectOptions,
    ) -> Result<NexusConnectSession, NexusAppError>;
    /// Wait for wallet approval and return the approved account.
    ///
    /// # Errors
    /// Returns an error if approval fails or the wallet response cannot be
    /// converted into a Nexus-approved account.
    fn await_approval(
        &self,
        session: &NexusConnectSession,
    ) -> Result<NexusApprovedAccount, NexusAppError>;
    /// Request a wallet signature for the canonical payload bytes.
    ///
    /// # Errors
    /// Returns an error if the transport cannot request or receive a wallet signature.
    fn request_signature(
        &self,
        session: &NexusConnectSession,
        signable: &NexusSignableTransaction,
    ) -> Result<NexusWalletSignature, NexusAppError>;
}
/// Torii submission dependency used by the facade.
pub trait NexusToriiSubmitter {
    /// Quote the exact unsigned payload before the wallet signs it.
    ///
    /// # Errors
    /// Returns an error if Torii rejects the draft or changes the selected
    /// payer, sponsor revision, or gas bound.
    fn quote_fee_payment(
        &self,
        payload: &TransactionPayload,
    ) -> Result<FeePaymentIntent, NexusAppError>;
    /// Submit the signed transaction and optionally wait for globally resolved `Applied` status.
    /// Return the exact submitted transaction. A requested wait requires a matching
    /// global, state-resolved `Applied` status with a positive block height.
    ///
    /// # Errors
    /// Returns an error if Torii submission or fixed finality waiting fails.
    fn submit_and_wait(
        &self,
        transaction: &SignedTransaction,
        options: NexusFinalizeOptions,
    ) -> Result<NexusTransferReceipt, NexusAppError>;
}
/// Placeholder Connect transport used when callers construct from a bare Torii client.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnsupportedConnectTransport;
impl NexusConnectTransport for UnsupportedConnectTransport {
    fn start_connect(
        &self,
        _config: &NexusAppConfig,
        _options: NexusConnectOptions,
    ) -> Result<NexusConnectSession, NexusAppError> {
        Err(NexusAppError::ConnectTransportUnavailable)
    }
    fn await_approval(
        &self,
        _session: &NexusConnectSession,
    ) -> Result<NexusApprovedAccount, NexusAppError> {
        Err(NexusAppError::ConnectTransportUnavailable)
    }
    fn request_signature(
        &self,
        _session: &NexusConnectSession,
        _signable: &NexusSignableTransaction,
    ) -> Result<NexusWalletSignature, NexusAppError> {
        Err(NexusAppError::ConnectTransportUnavailable)
    }
}
impl NexusToriiSubmitter for Client {
    fn quote_fee_payment(
        &self,
        payload: &TransactionPayload,
    ) -> Result<FeePaymentIntent, NexusAppError> {
        let quote = self
            .quote_fees(FeeQuoteRequest::AccountSignature { payload })
            .map_err(|err| NexusAppError::FeeQuote(err.to_string()))?;
        if !payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent)
        {
            return Err(NexusAppError::FeeQuote(
                "Torii changed the selected payer, sponsor revision, or gas bound".to_owned(),
            ));
        }
        quote
            .intent
            .validate()
            .map_err(|err| NexusAppError::FeeQuote(err.to_string()))?;
        Ok(quote.intent)
    }
    fn submit_and_wait(
        &self,
        transaction: &SignedTransaction,
        options: NexusFinalizeOptions,
    ) -> Result<NexusTransferReceipt, NexusAppError> {
        options.validate()?;
        let hash = self
            .submit_transaction(transaction)
            .map_err(|err| NexusAppError::Submit(err.to_string()))?;
        let status = options
            .wait
            .map(|wait| {
                self.wait_for_transaction_applied(hash, wait)
                    .map_err(|err| NexusAppError::StatusWait(err.to_string()))
            })
            .transpose()?;
        Ok(NexusTransferReceipt {
            signed_transaction: transaction.clone(),
            signed_transaction_hash_hex: hex::encode(hash.as_ref()),
            status,
        })
    }
}
/// High-level Nexus app facade.
#[derive(Debug, Clone)]
pub struct NexusAppClient<C = UnsupportedConnectTransport, S = Client> {
    config: NexusAppConfig,
    connect: C,
    submitter: S,
}
impl NexusAppClient<UnsupportedConnectTransport, Client> {
    /// Construct a facade over an existing blocking Torii client.
    ///
    /// Connect operations require constructing the generic client with a
    /// concrete [`NexusConnectTransport`].
    #[must_use]
    pub fn from_client(config: NexusAppConfig, client: Client) -> Self {
        Self {
            config,
            connect: UnsupportedConnectTransport,
            submitter: client,
        }
    }
}
impl<C, S> NexusAppClient<C, S>
where
    C: NexusConnectTransport,
    S: NexusToriiSubmitter,
{
    /// Construct a facade from explicit Connect and Torii dependencies.
    #[must_use]
    pub fn new(config: NexusAppConfig, connect: C, submitter: S) -> Self {
        Self {
            config,
            connect,
            submitter,
        }
    }
    /// Register an app-role Connect session and return wallet launch metadata.
    ///
    /// # Errors
    /// Returns an error if the configured Connect transport cannot register a session.
    pub fn start_connect(
        &self,
        options: NexusConnectOptions,
    ) -> Result<NexusConnectSession, NexusAppError> {
        self.connect.start_connect(&self.config, options)
    }
    /// Wait for wallet approval and cache the resolved account on the session.
    ///
    /// # Errors
    /// Returns an error if wallet approval fails, the approved signing key is
    /// unsupported, or it does not match the approved account.
    pub fn await_approval(
        &self,
        session: &mut NexusConnectSession,
    ) -> Result<NexusApprovedAccount, NexusAppError> {
        let mut approved = self.connect.await_approval(session)?;
        for asserted_account in [
            self.config.authority.as_ref(),
            session.approved_account.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if asserted_account != &approved.account_id {
                return Err(NexusAppError::SigningPublicKeyMismatch);
            }
        }
        let approved_signing_public_key =
            resolve_signing_public_key(&approved.account_id, Some(&approved.signing_public_key))?;
        for asserted_signing_public_key in [
            session.signing_public_key.as_ref(),
            self.config.signing_public_key.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            let _ = resolve_signing_public_key(
                &approved.account_id,
                Some(asserted_signing_public_key),
            )?;
        }
        approved.signing_public_key = approved_signing_public_key;
        session.approved_account = Some(approved.account_id.clone());
        session.signing_public_key = Some(approved.signing_public_key.clone());
        Ok(approved)
    }
    /// Build a canonical signable numeric asset transfer.
    ///
    /// # Errors
    /// Returns an error if the authority or signing key cannot be resolved, the
    /// selected key is malformed, or the selected signing algorithm is unsupported.
    pub fn build_transfer_draft(
        &self,
        input: NexusTransferInput,
    ) -> Result<NexusTransferDraft, NexusAppError> {
        let signable = self.build_signable_transfer(&input, None)?;
        Ok(NexusTransferDraft { input, signable })
    }
    /// Send a wallet `SIGN_REQUEST_TX` for the canonical transaction payload.
    ///
    /// # Errors
    /// Returns an error if the configured Connect transport cannot request or
    /// receive a wallet signature.
    pub fn request_signature(
        &self,
        session: &NexusConnectSession,
        signable: &NexusSignableTransaction,
    ) -> Result<NexusWalletSignature, NexusAppError> {
        for asserted_account in [
            self.config.authority.as_ref(),
            session.approved_account.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            if asserted_account != &signable.authority {
                return Err(NexusAppError::SigningPublicKeyMismatch);
            }
        }
        for signing_public_key in [
            signable.signing_public_key.as_ref(),
            session.signing_public_key.as_ref(),
            self.config.signing_public_key.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            let _ = resolve_signing_public_key(&signable.authority, Some(signing_public_key))?;
        }
        let key = resolve_signing_public_key(
            &signable.authority,
            signable
                .signing_public_key
                .as_ref()
                .or(session.signing_public_key.as_ref())
                .or(self.config.signing_public_key.as_ref()),
        )?;
        let signature = self.connect.request_signature(session, signable)?;
        verify_wallet_signature(signable, &key, signature.algorithm, &signature.signature)?;
        Ok(signature)
    }
    /// Build a signed transaction from a wallet signature, submit it to Torii,
    /// and optionally wait for globally resolved `Applied` pipeline status.
    ///
    /// # Errors
    /// Returns an error if the wallet signature is unsupported or malformed, if signed transaction
    /// verification fails, if the wait settings or receipt are invalid, or if Torii
    /// submission/status waiting fails.
    pub fn finalize_and_submit(
        &self,
        signable: NexusSignableTransaction,
        signature: NexusWalletSignature,
        options: NexusFinalizeOptions,
    ) -> Result<NexusTransferReceipt, NexusAppError> {
        options.validate()?;
        let NexusWalletSignature {
            algorithm,
            signature: signature_bytes,
        } = signature;
        for signing_public_key in [
            signable.signing_public_key.as_ref(),
            self.config.signing_public_key.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            let _ = resolve_signing_public_key(&signable.authority, Some(signing_public_key))?;
        }
        let key = resolve_signing_public_key(
            &signable.authority,
            signable
                .signing_public_key
                .as_ref()
                .or(self.config.signing_public_key.as_ref()),
        )?;
        let signature = verify_wallet_signature(&signable, &key, algorithm, &signature_bytes)?;
        let signed = signable
            .builder
            .try_build_with_signature(signature, &key)
            .map_err(|err| NexusAppError::SignatureVerification(err.to_string()))?;
        signed
            .verify_signature()
            .map_err(|err| NexusAppError::SignatureVerification(err.to_string()))?;
        let receipt = self.submitter.submit_and_wait(&signed, options)?;
        let hash = signed.hash();
        let local_hash_hex = hex::encode(hash.as_ref());
        if receipt.signed_transaction_hash_hex != local_hash_hex {
            return Err(NexusAppError::TransactionHashMismatch {
                local: local_hash_hex,
                submitted: receipt.signed_transaction_hash_hex,
            });
        }
        if receipt.signed_transaction != signed {
            return Err(NexusAppError::Submit(format!(
                "receipt for {local_hash_hex} contains a different signed transaction"
            )));
        }
        if let Some(status) = &receipt.status {
            status.validate_global_applied(hash).map_err(|err| {
                NexusAppError::StatusWait(format!("invalid status for {local_hash_hex}: {err}"))
            })?;
        } else if options.wait.is_some() {
            return Err(NexusAppError::StatusWait(format!(
                "receipt for {local_hash_hex} is missing the requested final status"
            )));
        }
        Ok(receipt)
    }
    /// Convenience wrapper over draft, wallet signature, finalize, submit, and wait.
    ///
    /// # Errors
    /// Returns an error if authority resolution, wallet signing, transaction
    /// verification, submission, or status waiting fails.
    pub fn transfer_with_wallet(
        &self,
        session: &NexusConnectSession,
        input: NexusTransferInput,
        options: NexusFinalizeOptions,
    ) -> Result<NexusTransferReceipt, NexusAppError> {
        options.validate()?;
        let authority = input
            .authority
            .clone()
            .or_else(|| session.approved_account.clone())
            .or_else(|| self.config.authority.clone())
            .ok_or(NexusAppError::MissingAuthority)?;
        if session
            .approved_account
            .as_ref()
            .zip(input.authority.as_ref())
            .is_some_and(|(approved, requested)| approved != requested)
        {
            return Err(NexusAppError::SigningPublicKeyMismatch);
        }
        let signing_public_key = resolve_signing_public_key(
            &authority,
            session
                .signing_public_key
                .as_ref()
                .or(self.config.signing_public_key.as_ref()),
        )?;
        if let Some(configured_signing_public_key) = self.config.signing_public_key.as_ref() {
            let _ = resolve_signing_public_key(&authority, Some(configured_signing_public_key))?;
        }
        let mut resolved_input = input;
        resolved_input.authority = Some(authority);
        let signable = self.build_signable_transfer(&resolved_input, Some(&signing_public_key))?;
        let signature = self.request_signature(session, &signable)?;
        self.finalize_and_submit(signable, signature, options)
    }
    fn build_signable_transfer(
        &self,
        input: &NexusTransferInput,
        signing_public_key: Option<&PublicKey>,
    ) -> Result<NexusSignableTransaction, NexusAppError> {
        let authority = input
            .authority
            .clone()
            .or_else(|| self.config.authority.clone())
            .ok_or(NexusAppError::MissingAuthority)?;
        for supplied_signing_public_key in
            [signing_public_key, self.config.signing_public_key.as_ref()]
                .into_iter()
                .flatten()
        {
            let _ = resolve_signing_public_key(&authority, Some(supplied_signing_public_key))?;
        }
        let signing_public_key = resolve_signing_public_key(
            &authority,
            signing_public_key.or(self.config.signing_public_key.as_ref()),
        )?;
        let signature_algorithm = signing_public_key
            .try_algorithm()
            .map_err(|source| NexusAppError::MalformedSigningPublicKey { source })?;
        let mut builder = TransactionBuilder::new(
            self.config.network_id,
            authority.clone(),
            input.fee_payment.clone(),
        )
        .with_instructions([Transfer::asset_quantity(
            input.source_asset_id.clone(),
            input.quantity.clone(),
            input.destination_account_id.clone(),
        )])
        .with_metadata(input.metadata.clone());
        if let Some(creation_time_ms) = input.creation_time_ms {
            builder.set_creation_time(Duration::from_millis(creation_time_ms));
        }
        if let Some(ttl) = input.ttl {
            builder.set_ttl(ttl);
        }
        if let Some(nonce) = input.nonce {
            builder.set_nonce(nonce);
        }
        let mut payload = builder
            .into_payload()
            .map_err(|err| NexusAppError::TransactionBuild(err.to_string()))?;
        let quoted_fee_payment = self.submitter.quote_fee_payment(&payload)?;
        if !payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quoted_fee_payment)
        {
            return Err(NexusAppError::FeeQuote(
                "quote changed the selected payer, sponsor revision, or gas bound".to_owned(),
            ));
        }
        quoted_fee_payment
            .validate()
            .map_err(|err| NexusAppError::FeeQuote(err.to_string()))?;
        payload.fee_payment = quoted_fee_payment;
        let builder = TransactionBuilder::from_payload(payload)
            .map_err(|err| NexusAppError::TransactionBuild(err.to_string()))?;
        let payload_bytes = builder.encode_payload();
        let payload_hash_hex = hex::encode(builder.payload_hash_bytes());
        Ok(NexusSignableTransaction {
            builder,
            payload_bytes,
            payload_hash_hex,
            authority,
            signature_algorithm,
            signing_public_key: Some(signing_public_key),
        })
    }
}
fn verify_wallet_signature(
    signable: &NexusSignableTransaction,
    key: &PublicKey,
    algorithm: Algorithm,
    bytes: &[u8],
) -> Result<iroha_crypto::Signature, NexusAppError> {
    let expected = key
        .try_algorithm()
        .map_err(|source| NexusAppError::MalformedSigningPublicKey { source })?;
    if algorithm != expected || signable.signature_algorithm != expected {
        return Err(NexusAppError::UnsupportedSignatureAlgorithm {
            algorithm: algorithm.as_static_str().to_owned(),
        });
    }
    let signature = iroha_crypto::parse_account_signature(algorithm, bytes)
        .map_err(|error| NexusAppError::InvalidSignature(error.to_string()))?;
    let hash = signable.builder.payload_hash_bytes();
    if signable.payload_bytes != signable.builder.encode_payload()
        || signable.payload_hash_hex != hex::encode(hash)
    {
        return Err(NexusAppError::InvalidSignature(
            "signable payload disagrees with the transaction builder".into(),
        ));
    }
    signature
        .verify(key, &hash)
        .map_err(|err| NexusAppError::SignatureVerification(err.to_string()))?;
    Ok(signature)
}
fn resolve_signing_public_key(
    account_id: &AccountId,
    explicit: Option<&PublicKey>,
) -> Result<PublicKey, NexusAppError> {
    // An ID does not yield its key: the caller names the signing key.
    let public_key = explicit
        .cloned()
        .ok_or(NexusAppError::MissingSigningPublicKey)?;
    public_key
        .try_algorithm()
        .map_err(|source| NexusAppError::MalformedSigningPublicKey { source })?;
    ensure_authority_matches_public_key(account_id, &public_key)?;
    Ok(public_key)
}
fn ensure_authority_matches_public_key(
    account_id: &AccountId,
    public_key: &PublicKey,
) -> Result<(), NexusAppError> {
    // `AccountId::new(key) == authority` (`specs/account_id_commitment.md`
    // section 6.2).
    match account_id.bind_signer_key(public_key) {
        Ok(_) => Ok(()),
        Err(SignerKeyError::NotSingleKey(_)) => Err(NexusAppError::MissingSigningPublicKey),
        Err(SignerKeyError::KeyMismatch | SignerKeyError::MalformedKey) => {
            Err(NexusAppError::SigningPublicKeyMismatch)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{KeyPair, Signature};
    use iroha_data_model::{
        account::address::{self, ChainDiscriminantGuard},
        asset::AssetDefinitionId,
    };
    use iroha_model_base::name::Name;
    use iroha_primitives::json::Json;
    use norito::json::Value as JsonValue;
    use std::{cell::RefCell, rc::Rc};
    const FIXTURE: &str = include_str!("../../../fixtures/sdk/nexus_connect_transfer_v1.json");
    fn test_network_id() -> NetworkId {
        NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(
                iroha_crypto::Hash::prehashed([0xA5; 32]),
            ),
        )
    }
    fn wallet_signature_for(
        key_pair: &KeyPair,
        signable: &NexusSignableTransaction,
    ) -> NexusWalletSignature {
        let signature = Signature::try_new(
            key_pair.private_key(),
            &signable.builder.payload_hash_bytes(),
        )
        .expect("Nexus app wallet signature fixture should sign");
        NexusWalletSignature {
            algorithm: signable.signature_algorithm,
            signature: signature.payload().to_vec(),
        }
    }
    fn checked_ed25519_keypair() -> KeyPair {
        KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .expect("generate checked Nexus app Ed25519 fixture keypair")
    }
    fn draft_config(key_pair: &KeyPair) -> NexusAppConfig {
        NexusAppConfig {
            signing_public_key: Some(key_pair.public_key().clone()),
            ..NexusAppConfig::new("test-chain".into(), test_network_id())
        }
    }
    #[derive(Debug, Clone)]
    struct FakeConnect {
        account: AccountId,
        signing_public_key: PublicKey,
        signature: Vec<u8>,
        requested_payloads: Rc<RefCell<Vec<Vec<u8>>>>,
    }
    impl NexusConnectTransport for FakeConnect {
        fn start_connect(
            &self,
            _config: &NexusAppConfig,
            options: NexusConnectOptions,
        ) -> Result<NexusConnectSession, NexusAppError> {
            let sid = options.sid.unwrap_or_else(|| "test-sid".to_owned());
            Ok(NexusConnectSession {
                sid: sid.clone(),
                wallet_launch_uri: format!("iroha://connect?sid={sid}&role=wallet"),
                app_launch_uri: None,
                token_app: Some("app-token".to_owned()),
                token_wallet: Some("wallet-token".to_owned()),
                token_management: Some("management-token".to_owned()),
                token_relay: Some("relay-token".to_owned()),
                approved_account: None,
                signing_public_key: None,
            })
        }
        fn await_approval(
            &self,
            _session: &NexusConnectSession,
        ) -> Result<NexusApprovedAccount, NexusAppError> {
            Ok(NexusApprovedAccount {
                account_id: self.account.clone(),
                signing_public_key: self.signing_public_key.clone(),
            })
        }
        fn request_signature(
            &self,
            _session: &NexusConnectSession,
            signable: &NexusSignableTransaction,
        ) -> Result<NexusWalletSignature, NexusAppError> {
            self.requested_payloads
                .borrow_mut()
                .push(signable.payload_bytes.clone());
            Ok(NexusWalletSignature {
                algorithm: Algorithm::Ed25519,
                signature: self.signature.clone(),
            })
        }
    }
    #[derive(Debug, Clone)]
    struct ApprovalKeyConnect {
        account: AccountId,
        signing_public_key: PublicKey,
    }
    impl NexusConnectTransport for ApprovalKeyConnect {
        fn start_connect(
            &self,
            _config: &NexusAppConfig,
            _options: NexusConnectOptions,
        ) -> Result<NexusConnectSession, NexusAppError> {
            unreachable!("the approval-key fixture starts from an existing caller session")
        }
        fn await_approval(
            &self,
            _session: &NexusConnectSession,
        ) -> Result<NexusApprovedAccount, NexusAppError> {
            Ok(NexusApprovedAccount {
                account_id: self.account.clone(),
                signing_public_key: self.signing_public_key.clone(),
            })
        }
        fn request_signature(
            &self,
            _session: &NexusConnectSession,
            _signable: &NexusSignableTransaction,
        ) -> Result<NexusWalletSignature, NexusAppError> {
            unreachable!("a mismatched approval key must fail before signing")
        }
    }
    #[derive(Debug, Clone, Default)]
    struct FakeSubmitter {
        submitted_hashes: Rc<RefCell<Vec<String>>>,
        receipt_override: Option<NexusTransferReceipt>,
    }
    impl NexusToriiSubmitter for FakeSubmitter {
        fn quote_fee_payment(
            &self,
            payload: &TransactionPayload,
        ) -> Result<FeePaymentIntent, NexusAppError> {
            Ok(payload.fee_payment.clone())
        }
        fn submit_and_wait(
            &self,
            transaction: &SignedTransaction,
            _options: NexusFinalizeOptions,
        ) -> Result<NexusTransferReceipt, NexusAppError> {
            let hash_hex = hex::encode(transaction.hash().as_ref());
            self.submitted_hashes.borrow_mut().push(hash_hex.clone());
            if let Some(receipt) = &self.receipt_override {
                return Ok(receipt.clone());
            }
            Ok(NexusTransferReceipt {
                signed_transaction: transaction.clone(),
                signed_transaction_hash_hex: hash_hex,
                status: None,
            })
        }
    }
    #[derive(Debug, Clone)]
    struct MismatchedHashSubmitter;
    impl NexusToriiSubmitter for MismatchedHashSubmitter {
        fn quote_fee_payment(
            &self,
            payload: &TransactionPayload,
        ) -> Result<FeePaymentIntent, NexusAppError> {
            Ok(payload.fee_payment.clone())
        }
        fn submit_and_wait(
            &self,
            transaction: &SignedTransaction,
            _options: NexusFinalizeOptions,
        ) -> Result<NexusTransferReceipt, NexusAppError> {
            Ok(NexusTransferReceipt {
                signed_transaction: transaction.clone(),
                signed_transaction_hash_hex: "00".repeat(32),
                status: None,
            })
        }
    }
    #[derive(Debug, Clone)]
    struct MismatchedQuoteSubmitter;
    impl NexusToriiSubmitter for MismatchedQuoteSubmitter {
        fn quote_fee_payment(
            &self,
            _payload: &TransactionPayload,
        ) -> Result<FeePaymentIntent, NexusAppError> {
            Ok(FeePaymentIntent::authority(
                Vec::new(),
                std::num::NonZeroU64::new(1),
            ))
        }
        fn submit_and_wait(
            &self,
            _transaction: &SignedTransaction,
            _options: NexusFinalizeOptions,
        ) -> Result<NexusTransferReceipt, NexusAppError> {
            unreachable!("a mismatched quote must fail before submission")
        }
    }
    #[derive(Debug)]
    struct FailingSubmitter {
        error: NexusAppError,
    }
    impl NexusToriiSubmitter for FailingSubmitter {
        fn quote_fee_payment(
            &self,
            payload: &TransactionPayload,
        ) -> Result<FeePaymentIntent, NexusAppError> {
            Ok(payload.fee_payment.clone())
        }
        fn submit_and_wait(
            &self,
            _transaction: &SignedTransaction,
            _options: NexusFinalizeOptions,
        ) -> Result<NexusTransferReceipt, NexusAppError> {
            Err(match &self.error {
                NexusAppError::Submit(message) => NexusAppError::Submit(message.clone()),
                NexusAppError::StatusWait(message) => NexusAppError::StatusWait(message.clone()),
                other => panic!("unexpected fake submitter error: {other:?}"),
            })
        }
    }
    fn sample_input(authority: AccountId) -> NexusTransferInput {
        let definition = AssetDefinitionId::from_uuid_bytes([
            0x22, 0x22, 0x22, 0x22, 0x22, 0x22, 0x42, 0x22, 0x82, 0x22, 0x22, 0x22, 0x22, 0x22,
            0x22, 0x22,
        ])
        .expect("sample asset definition UUID is valid");
        NexusTransferInput {
            source_asset_id: AssetId::new(definition, authority.clone()),
            quantity: "1.25".parse().expect("quantity"),
            destination_account_id: authority.clone(),
            authority: Some(authority),
            metadata: Metadata::default(),
            fee_payment: FeePaymentIntent::authority(Vec::new(), None),
            creation_time_ms: Some(1_700_000_000_000),
            ttl: Some(Duration::from_secs(60)),
            nonce: Some(NonZeroU32::new(7).expect("nonzero")),
        }
    }
    fn fixture_string(key: &str) -> String {
        let needle = format!("\"{key}\": \"");
        let start = FIXTURE.find(&needle).expect("fixture key") + needle.len();
        let rest = &FIXTURE[start..];
        rest[..rest.find('"').expect("fixture string terminator")].to_owned()
    }
    fn fixture_error_case(name: &str) -> JsonValue {
        let root: JsonValue = norito::json::from_str(FIXTURE).expect("decode shared Nexus fixture");
        root.get("error_cases")
            .and_then(JsonValue::as_array)
            .expect("fixture error cases")
            .iter()
            .find(|case| case.get("name").and_then(JsonValue::as_str) == Some(name))
            .cloned()
            .expect("named fixture error case")
    }
    fn fixture_network_id() -> NetworkId {
        let literal = fixture_string("network_id");
        let encoded = norito::json::to_json(&literal).expect("encode fixture NetworkId literal");
        let network_id = norito::json::from_str::<NetworkId>(&encoded)
            .expect("decode canonical fixture NetworkId literal");
        assert_eq!(
            norito::json::to_json(&network_id).expect("re-encode fixture NetworkId"),
            encoded,
            "fixture NetworkId must use the canonical checksummed JSON spelling"
        );
        network_id
    }
    fn fixture_u64(key: &str) -> u64 {
        let needle = format!("\"{key}\": ");
        let start = FIXTURE.find(&needle).expect("fixture numeric key") + needle.len();
        let rest = &FIXTURE[start..];
        let end = rest
            .find(|ch: char| !ch.is_ascii_digit())
            .expect("fixture numeric terminator");
        rest[..end].parse().expect("fixture integer")
    }
    fn fixture_account(key: &str) -> AccountId {
        AccountId::parse_encoded(&fixture_string(key)).expect("fixture account")
    }
    fn fixture_address_context() -> ChainDiscriminantGuard {
        ChainDiscriminantGuard::enter(
            u16::try_from(fixture_u64("account_chain_discriminant"))
                .expect("fixture address discriminant fits u16"),
        )
    }
    #[test]
    fn nexus_app_fixture_address_context_is_scoped_and_strict() {
        let _outer = ChainDiscriminantGuard::enter(42);
        let literal = fixture_string("authority");
        assert!(AccountId::parse_encoded(&literal).is_err());
        {
            let _fixture_context = fixture_address_context();
            let account = fixture_account("authority");
            assert_eq!(account.canonical_i105().expect("fixture address"), literal);
            let foreign_literal = account
                .to_account_address()
                .expect("account address")
                .to_i105_for_discriminant(42)
                .expect("foreign address");
            assert!(AccountId::parse_encoded(&foreign_literal).is_err());
        }
        assert_eq!(address::chain_discriminant(), 42);
        assert!(AccountId::parse_encoded(&literal).is_err());
    }
    fn fixture_transfer_input() -> NexusTransferInput {
        let authority = fixture_account("authority");
        let source_asset = fixture_string("source_asset_id");
        let (definition, source_account) = source_asset.split_once('#').expect("asset separator");
        assert_eq!(source_account, fixture_string("authority"));
        let mut metadata = Metadata::default();
        metadata.insert(
            "purpose".parse::<Name>().expect("metadata key"),
            Json::from("nexus-app-fixture"),
        );
        NexusTransferInput {
            source_asset_id: AssetId::new(
                definition.parse().expect("asset definition"),
                authority.clone(),
            ),
            quantity: fixture_string("quantity").parse().expect("quantity"),
            destination_account_id: fixture_account("destination_account_id"),
            authority: Some(authority),
            metadata,
            fee_payment: FeePaymentIntent::authority(Vec::new(), None),
            creation_time_ms: Some(fixture_u64("creation_time_ms")),
            ttl: Some(Duration::from_millis(fixture_u64("ttl_ms"))),
            nonce: Some(
                NonZeroU32::new(u32::try_from(fixture_u64("nonce")).expect("nonce fits u32"))
                    .expect("nonce"),
            ),
        }
    }
    #[test]
    fn nexus_app_standalone_draft_requires_the_public_key_even_with_an_account() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let client = NexusAppClient::new(
            NexusAppConfig::new("test-chain".into(), test_network_id()),
            UnsupportedConnectTransport,
            // Resolving the missing key must precede even an invalid quote.
            MismatchedQuoteSubmitter,
        );
        let error = client
            .build_transfer_draft(sample_input(account))
            .expect_err("an account ID alone does not provide its signing key");
        assert!(matches!(error, NexusAppError::MissingSigningPublicKey));
        assert_eq!(error.code(), "missing_signing_public_key");
    }
    #[test]
    fn nexus_app_rejects_quote_that_changes_signature_bound_gas_selection() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let client = NexusAppClient::new(
            draft_config(&key_pair),
            UnsupportedConnectTransport,
            MismatchedQuoteSubmitter,
        );
        let error = client
            .build_transfer_draft(sample_input(account))
            .expect_err("mismatched fee quote must fail before wallet signing");
        assert!(matches!(error, NexusAppError::FeeQuote(_)));
    }
    #[test]
    fn nexus_app_builds_transfer_draft_and_finalizes_wallet_signature() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let config = NexusAppConfig {
            authority: Some(account.clone()),
            ..draft_config(&key_pair)
        };
        let bootstrap_client = NexusAppClient::new(
            config.clone(),
            UnsupportedConnectTransport,
            FakeSubmitter::default(),
        );
        let draft = bootstrap_client
            .build_transfer_draft(sample_input(account.clone()))
            .expect("draft");
        assert!(!draft.signable.payload_bytes.is_empty());
        assert_eq!(
            draft.signable.payload_hash_hex,
            hex::encode(draft.signable.builder.payload_hash_bytes())
        );
        let wallet_signature = wallet_signature_for(&key_pair, &draft.signable);
        let submitter = FakeSubmitter::default();
        let client = NexusAppClient::new(config, UnsupportedConnectTransport, submitter.clone());
        let receipt = client
            .finalize_and_submit(
                draft.signable,
                wallet_signature,
                NexusFinalizeOptions::default(),
            )
            .expect("receipt");
        assert!(receipt.signed_transaction.verify_signature().is_ok());

        assert_eq!(submitter.submitted_hashes.borrow().len(), 1);
    }
    #[test]
    fn nexus_app_transfer_with_wallet_runs_connect_sign_submit_flow() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let config = NexusAppConfig {
            authority: Some(account.clone()),
            ..NexusAppConfig::new("test-chain".into(), test_network_id())
        };
        let draft = NexusAppClient::new(
            draft_config(&key_pair),
            UnsupportedConnectTransport,
            FakeSubmitter::default(),
        )
        .build_transfer_draft(sample_input(account.clone()))
        .expect("draft");
        let signature = wallet_signature_for(&key_pair, &draft.signable).signature;
        let connect = FakeConnect {
            account: account.clone(),
            signing_public_key: key_pair.public_key().clone(),
            signature,
            requested_payloads: Rc::new(RefCell::new(Vec::new())),
        };
        let submitter = FakeSubmitter::default();
        let client = NexusAppClient::new(config, connect.clone(), submitter.clone());
        let mut session = client
            .start_connect(NexusConnectOptions {
                sid: Some("sid-1".to_owned()),
                node: None,
            })
            .expect("session");
        client.await_approval(&mut session).expect("approval");
        let error = client
            .transfer_with_wallet(
                &session,
                sample_input(account.clone()),
                NexusFinalizeOptions {
                    wait: Some(TransactionWaitOptions {
                        timeout: Duration::ZERO,
                        ..TransactionWaitOptions::default()
                    }),
                },
            )
            .expect_err("an impossible wait must fail before asking the wallet to sign");
        assert_eq!(error.code(), "status_wait_failed");
        assert!(connect.requested_payloads.borrow().is_empty());
        assert!(submitter.submitted_hashes.borrow().is_empty());
        let receipt = client
            .transfer_with_wallet(
                &session,
                sample_input(account),
                NexusFinalizeOptions::default(),
            )
            .expect("receipt");
        assert!(receipt.signed_transaction.verify_signature().is_ok());
        assert_eq!(connect.requested_payloads.borrow().len(), 1);
        assert_eq!(submitter.submitted_hashes.borrow().len(), 1);
    }
    #[test]
    fn nexus_app_transfer_payload_matches_shared_fixture() {
        let _fixture_context = fixture_address_context();
        let public_key = PublicKey::from_bytes(
            Algorithm::Ed25519,
            &hex::decode(fixture_string("signing_public_key_hex")).expect("public key hex"),
        )
        .expect("fixture public key");
        let config = NexusAppConfig {
            signing_public_key: Some(public_key),
            ..NexusAppConfig::new(
                fixture_string("chain_id")
                    .parse()
                    .expect("fixture chain id"),
                fixture_network_id(),
            )
        };
        let client = NexusAppClient::new(
            config,
            UnsupportedConnectTransport,
            FakeSubmitter::default(),
        );
        let draft = client
            .build_transfer_draft(fixture_transfer_input())
            .expect("fixture draft");
        assert_eq!(
            hex::encode(&draft.signable.payload_bytes),
            fixture_string("payload_bytes_hex")
        );
        assert_eq!(
            draft.signable.payload_hash_hex,
            fixture_string("payload_hash_hex")
        );
    }
    #[test]
    fn nexus_app_signed_transaction_hash_matches_shared_fixture() {
        let _fixture_context = fixture_address_context();
        let public_key = PublicKey::from_bytes(
            Algorithm::Ed25519,
            &hex::decode(fixture_string("signing_public_key_hex")).expect("public key hex"),
        )
        .expect("fixture public key");
        let config = NexusAppConfig {
            signing_public_key: Some(public_key),
            ..NexusAppConfig::new(
                fixture_string("chain_id")
                    .parse()
                    .expect("fixture chain id"),
                fixture_network_id(),
            )
        };
        let submitter = FakeSubmitter::default();
        let client = NexusAppClient::new(config, UnsupportedConnectTransport, submitter);
        let draft = client
            .build_transfer_draft(fixture_transfer_input())
            .expect("fixture draft");
        let receipt = client
            .finalize_and_submit(
                draft.signable,
                NexusWalletSignature {
                    algorithm: Algorithm::Ed25519,
                    signature: hex::decode(fixture_string("wallet_signature_hex"))
                        .expect("wallet signature hex"),
                },
                NexusFinalizeOptions::default(),
            )
            .expect("fixture receipt");
        assert_eq!(
            receipt.signed_transaction_hash_hex,
            fixture_string("signed_transaction_hash_hex")
        );
    }
    #[test]
    fn nexus_app_error_codes_are_stable() {
        assert_eq!(
            NexusAppError::UnsupportedSignatureAlgorithm {
                algorithm: "secp256k1".to_owned(),
            }
            .code(),
            "unsupported_signature_algorithm"
        );
        assert_eq!(
            NexusAppError::MissingSigningPublicKey.code(),
            "missing_signing_public_key"
        );
        assert_eq!(
            NexusAppError::SigningPublicKeyMismatch.code(),
            "approval_account_mismatch"
        );
        assert_eq!(
            NexusAppError::TransactionHashMismatch {
                local: "local".to_owned(),
                submitted: "submitted".to_owned(),
            }
            .code(),
            "transaction_hash_mismatch"
        );
        assert_eq!(
            NexusAppError::ConnectTransportUnavailable.code(),
            "connect_transport_unavailable"
        );
        assert_eq!(NexusAppError::MissingAuthority.code(), "missing_authority");
        assert_eq!(
            NexusAppError::InvalidSignature("bad".to_owned()).code(),
            "invalid_signature"
        );
        assert_eq!(
            NexusAppError::Submit("down".to_owned()).code(),
            "submit_failed"
        );
        assert_eq!(
            NexusAppError::StatusWait("timeout".to_owned()).code(),
            "status_wait_failed"
        );
    }
    #[test]
    fn nexus_app_rejects_shared_fixture_approval_key_substitution() {
        let _fixture_context = fixture_address_context();
        let account = fixture_account("authority");
        // The fixture's approval frame carries the authority's own key.
        let configured_public_key = PublicKey::from_bytes(
            Algorithm::Ed25519,
            &hex::decode(fixture_string("signing_public_key_hex"))
                .expect("decode fixture approval key hex"),
        )
        .expect("fixture approval key");
        assert_eq!(AccountId::new(configured_public_key.clone()), account);
        let error_case = fixture_error_case("approval signing key mismatch");
        let approval_frame = error_case
            .get("approval_frame")
            .and_then(JsonValue::as_object)
            .expect("fixture mismatch approval frame");
        let alternate_public_key = PublicKey::from_bytes(
            Algorithm::Ed25519,
            &hex::decode(
                approval_frame
                    .get("signing_public_key_hex")
                    .and_then(JsonValue::as_str)
                    .expect("alternate fixture approval key hex"),
            )
            .expect("decode alternate fixture approval key hex"),
        )
        .expect("alternate fixture approval key");
        let connect = ApprovalKeyConnect {
            account: account.clone(),
            signing_public_key: alternate_public_key,
        };
        let client = NexusAppClient::new(
            NexusAppConfig {
                authority: Some(account),
                signing_public_key: Some(configured_public_key),
                ..NexusAppConfig::new(
                    fixture_string("chain_id")
                        .parse()
                        .expect("fixture chain id"),
                    fixture_network_id(),
                )
            },
            connect,
            FakeSubmitter::default(),
        );
        let mut caller_session = NexusConnectSession {
            sid: fixture_string("sid"),
            wallet_launch_uri: fixture_string("wallet_launch_uri"),
            app_launch_uri: None,
            token_app: None,
            token_wallet: None,
            token_management: None,
            token_relay: None,
            approved_account: None,
            signing_public_key: None,
        };

        let error = client
            .await_approval(&mut caller_session)
            .expect_err("alternate valid approval key must not control fixture authority");

        assert_eq!(
            error.code(),
            error_case
                .get("expected_code")
                .and_then(JsonValue::as_str)
                .expect("fixture mismatch error code")
        );
        assert_eq!(caller_session.sid, fixture_string("sid"));
        assert!(caller_session.approved_account.is_none());
        assert!(caller_session.signing_public_key.is_none());
    }
    #[test]
    fn nexus_app_finalizes_account_signatures_with_the_controller_algorithm() {
        for algorithm in [Algorithm::MlDsa, Algorithm::MlDsa87, Algorithm::Secp256k1] {
            let key = KeyPair::try_random_with_algorithm(algorithm).expect("generate controller");
            let account = AccountId::new(key.public_key().clone());
            let client = NexusAppClient::new(
                NexusAppConfig {
                    authority: Some(account.clone()),
                    ..draft_config(&key)
                },
                UnsupportedConnectTransport,
                FakeSubmitter::default(),
            );
            let draft = client
                .build_transfer_draft(sample_input(account))
                .expect("draft");
            assert_eq!(draft.signable.signature_algorithm, algorithm);
            let signature = wallet_signature_for(&key, &draft.signable);
            let mislabeled = NexusWalletSignature {
                algorithm: Algorithm::Ed25519,
                signature: signature.signature.clone(),
            };
            assert_eq!(
                client
                    .finalize_and_submit(
                        draft.signable.clone(),
                        mislabeled,
                        NexusFinalizeOptions::default()
                    )
                    .expect_err("wrong label")
                    .code(),
                "unsupported_signature_algorithm"
            );
            client
                .finalize_and_submit(draft.signable, signature, NexusFinalizeOptions::default())
                .expect("valid controller signature");
        }
    }
    #[test]
    fn nexus_app_rejects_authority_mismatch_before_requesting_signature() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let other = AccountId::new(checked_ed25519_keypair().public_key().clone());
        let connect = FakeConnect {
            account: account.clone(),
            signing_public_key: key_pair.public_key().clone(),
            signature: vec![7; 64],
            requested_payloads: Rc::new(RefCell::new(Vec::new())),
        };
        let client = NexusAppClient::new(
            NexusAppConfig {
                authority: Some(account.clone()),
                ..NexusAppConfig::new("test-chain".into(), test_network_id())
            },
            connect.clone(),
            FakeSubmitter::default(),
        );
        let mut session = client
            .start_connect(NexusConnectOptions::default())
            .expect("session");
        client.await_approval(&mut session).expect("approval");
        let error = client
            .transfer_with_wallet(
                &session,
                sample_input(other),
                NexusFinalizeOptions::default(),
            )
            .expect_err("authority mismatch");
        assert_eq!(error.code(), "approval_account_mismatch");
        assert!(connect.requested_payloads.borrow().is_empty());
    }
    #[test]
    fn nexus_app_rejects_invalid_signature_length_before_submission() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let client = NexusAppClient::new(
            NexusAppConfig {
                authority: Some(account.clone()),
                ..draft_config(&key_pair)
            },
            UnsupportedConnectTransport,
            FakeSubmitter::default(),
        );
        let draft = client
            .build_transfer_draft(sample_input(account))
            .expect("draft");
        let error = client
            .finalize_and_submit(
                draft.signable,
                NexusWalletSignature {
                    algorithm: Algorithm::Ed25519,
                    signature: vec![7; 63],
                },
                NexusFinalizeOptions::default(),
            )
            .expect_err("invalid signature");
        assert_eq!(error.code(), "invalid_signature");
    }
    #[test]
    fn nexus_app_rejects_all_zero_wallet_signature_before_submission() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let submitter = FakeSubmitter::default();
        let client = NexusAppClient::new(
            NexusAppConfig {
                authority: Some(account.clone()),
                ..draft_config(&key_pair)
            },
            UnsupportedConnectTransport,
            submitter.clone(),
        );
        let draft = client
            .build_transfer_draft(sample_input(account))
            .expect("draft");
        let error = client
            .finalize_and_submit(
                draft.signable,
                NexusWalletSignature {
                    algorithm: Algorithm::Ed25519,
                    signature: vec![0; 64],
                },
                NexusFinalizeOptions::default(),
            )
            .expect_err("all-zero signature material must reject");
        assert_eq!(error.code(), "invalid_signature");
        assert!(
            error.to_string().contains("all zero"),
            "unexpected error: {error}"
        );
        assert!(submitter.submitted_hashes.borrow().is_empty());
    }
    #[test]
    fn nexus_app_rejects_malformed_ed25519_wallet_signature_r_before_submission() {
        const SMALL_ORDER_R: [u8; 32] = [
            1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0,
        ];
        const NONCANONICAL_R: [u8; 32] = [
            0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0x7f,
        ];
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        for (label, replacement_r) in [
            ("small-order", SMALL_ORDER_R),
            ("noncanonical", NONCANONICAL_R),
        ] {
            let submitter = FakeSubmitter::default();
            let client = NexusAppClient::new(
                NexusAppConfig {
                    authority: Some(account.clone()),
                    ..draft_config(&key_pair)
                },
                UnsupportedConnectTransport,
                submitter.clone(),
            );
            let draft = client
                .build_transfer_draft(sample_input(account.clone()))
                .expect("draft");
            let mut signature = wallet_signature_for(&key_pair, &draft.signable);
            signature.signature[..replacement_r.len()].copy_from_slice(&replacement_r);
            let error = match client.finalize_and_submit(
                draft.signable,
                signature,
                NexusFinalizeOptions::default(),
            ) {
                Ok(_) => panic!("{label} Ed25519 wallet signature R must reject before submission"),
                Err(error) => error,
            };
            assert_eq!(error.code(), "invalid_signature");
            assert!(
                submitter.submitted_hashes.borrow().is_empty(),
                "{label} Ed25519 wallet signature R must not be submitted"
            );
        }
    }
    #[test]
    fn nexus_app_checks_wait_settings_before_calling_the_submitter() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let submitter = FakeSubmitter::default();
        let client = NexusAppClient::new(
            draft_config(&key_pair),
            UnsupportedConnectTransport,
            submitter.clone(),
        );
        let draft = client
            .build_transfer_draft(sample_input(account))
            .expect("draft");
        let signature = wallet_signature_for(&key_pair, &draft.signable);
        for (timeout, poll_interval) in [
            (Duration::from_secs(1), Duration::ZERO),
            (Duration::MAX, Duration::from_secs(1)),
            (Duration::ZERO, Duration::from_secs(1)),
        ] {
            let error = client
                .finalize_and_submit(
                    draft.signable.clone(),
                    signature.clone(),
                    NexusFinalizeOptions {
                        wait: Some(TransactionWaitOptions {
                            timeout,
                            poll_interval,
                        }),
                    },
                )
                .expect_err("invalid wait");
            assert_eq!(error.code(), "status_wait_failed");
            assert!(submitter.submitted_hashes.borrow().is_empty());
        }
    }
    #[test]
    fn nexus_app_requires_exact_global_applied_receipts_for_requested_waits() {
        use iroha_torii_shared::{PipelineTransactionStatus, PipelineTransactionStatusResponse};

        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let mut client = NexusAppClient::new(
            draft_config(&key_pair),
            UnsupportedConnectTransport,
            FakeSubmitter::default(),
        );
        let mut input = sample_input(account);
        let draft = client.build_transfer_draft(input.clone()).expect("draft");
        let signature = wallet_signature_for(&key_pair, &draft.signable);
        let without_wait = NexusFinalizeOptions::default();
        let with_wait = NexusFinalizeOptions {
            wait: Some(TransactionWaitOptions::default()),
        };
        let mut receipt = client
            .finalize_and_submit(draft.signable.clone(), signature.clone(), without_wait)
            .expect("an admission receipt needs no status");
        input.nonce = NonZeroU32::new(8);
        let other = client.build_transfer_draft(input).expect("different draft");
        let other_signature = wallet_signature_for(&key_pair, &other.signable);
        let other = client
            .finalize_and_submit(other.signable, other_signature, without_wait)
            .expect("different transaction");
        let mut submit = |receipt: &NexusTransferReceipt, options| {
            client.submitter.receipt_override = Some(receipt.clone());
            client.finalize_and_submit(draft.signable.clone(), signature.clone(), options)
        };
        let missing = submit(&receipt, with_wait).expect_err("missing status");
        assert_eq!(missing.code(), "status_wait_failed");
        let mut swapped = receipt.clone();
        swapped.signed_transaction = other.signed_transaction;
        assert!(submit(&swapped, without_wait).is_err());

        let hash = receipt.signed_transaction_hash_hex.clone();
        let response = PipelineTransactionStatusResponse::new(
            hash.clone(),
            PipelineTransactionStatus {
                kind: "Applied".to_owned(),
                block_height: Some(7),
            },
            "global".to_owned(),
            "state".to_owned(),
        );
        let applied = TransactionWaitOutcome {
            hash,
            terminal_kind: response.status.kind.clone(),
            attempts: 1,
            elapsed_ms: 0,
            block_height: response.status.block_height,
            scope: response.scope.clone(),
            resolved_from: response.resolved_from.clone(),
            r#final: response,
        };
        receipt.status = Some(applied.clone());
        submit(&receipt, with_wait).expect("matching state-resolved global Applied");
        let mut reject = |status| {
            receipt.status = Some(status);
            for options in [with_wait, without_wait] {
                let error = submit(&receipt, options).expect_err("invalid status");
                assert_eq!(error.code(), "status_wait_failed");
            }
        };
        let mut status = applied.clone();
        status.hash = other.signed_transaction_hash_hex;
        reject(status.clone());
        status.r#final.hash.clone_from(&status.hash);
        reject(status);
        let mut status = applied.clone();
        status.scope = "local".to_owned();
        reject(status.clone());
        status.r#final.scope.clone_from(&status.scope);
        reject(status);
        let mut status = applied.clone();
        status.resolved_from = "cache".to_owned();
        reject(status.clone());
        status
            .r#final
            .resolved_from
            .clone_from(&status.resolved_from);
        reject(status);
        let mut status = applied.clone();
        status.terminal_kind = "Rejected".to_owned();
        reject(status.clone());
        status.r#final.status.kind.clone_from(&status.terminal_kind);
        reject(status);
        let mut status = applied;
        status.block_height = Some(8);
        reject(status.clone());
        status.block_height = None;
        status.r#final.status.block_height = None;
        reject(status);
    }
    #[test]
    fn nexus_app_rejects_transaction_hash_mismatch() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let client = NexusAppClient::new(
            NexusAppConfig {
                authority: Some(account.clone()),
                ..draft_config(&key_pair)
            },
            UnsupportedConnectTransport,
            MismatchedHashSubmitter,
        );
        let draft = client
            .build_transfer_draft(sample_input(account))
            .expect("draft");
        let wallet_signature = wallet_signature_for(&key_pair, &draft.signable);
        let error = client
            .finalize_and_submit(
                draft.signable,
                wallet_signature,
                NexusFinalizeOptions::default(),
            )
            .expect_err("hash mismatch");
        assert_eq!(error.code(), "transaction_hash_mismatch");
    }
    #[test]
    fn nexus_app_preserves_submit_and_status_wait_error_codes() {
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let config = NexusAppConfig {
            authority: Some(account.clone()),
            ..draft_config(&key_pair)
        };
        for (error, expected_code) in [
            (NexusAppError::Submit("down".to_owned()), "submit_failed"),
            (
                NexusAppError::StatusWait("timeout".to_owned()),
                "status_wait_failed",
            ),
        ] {
            let client = NexusAppClient::new(
                config.clone(),
                UnsupportedConnectTransport,
                FailingSubmitter { error },
            );
            let draft = client
                .build_transfer_draft(sample_input(account.clone()))
                .expect("draft");
            let wallet_signature = wallet_signature_for(&key_pair, &draft.signable);
            let error = client
                .finalize_and_submit(
                    draft.signable,
                    wallet_signature,
                    NexusFinalizeOptions::default(),
                )
                .expect_err("submitter failure");
            assert_eq!(error.code(), expected_code);
        }
    }
    #[test]
    fn signing_key_must_be_the_single_key_of_the_authority() {
        use iroha_data_model::account::{MultisigMember, MultisigPolicy};
        let key_pair = checked_ed25519_keypair();
        let account = AccountId::new(key_pair.public_key().clone());
        let other = checked_ed25519_keypair();
        assert!(ensure_authority_matches_public_key(&account, key_pair.public_key()).is_ok());
        assert_eq!(
            ensure_authority_matches_public_key(&account, other.public_key())
                .expect_err("another key does not control the authority")
                .code(),
            "approval_account_mismatch"
        );
        let multisig = AccountId::new_multisig(
            MultisigPolicy::new(
                1,
                vec![MultisigMember::new(key_pair.public_key().clone(), 1).expect("member")],
            )
            .expect("policy"),
        );
        // A member key never signs for a multisig authority directly.
        for explicit in [Some(key_pair.public_key()), None] {
            assert_eq!(
                resolve_signing_public_key(&multisig, explicit)
                    .expect_err("a multisig authority has no signing key")
                    .code(),
                "missing_signing_public_key"
            );
        }
        assert_eq!(
            resolve_signing_public_key(&account, Some(key_pair.public_key()))
                .expect("the authority's own key"),
            *key_pair.public_key()
        );
    }
}
