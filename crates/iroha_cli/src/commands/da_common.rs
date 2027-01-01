//! Shared data-availability ingest helpers reused by the Taikai tooling and the
//! standalone `iroha app da` commands.
use eyre::{Result, WrapErr, eyre};
use iroha::{
    client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
        canonical_request_timestamp_header_value,
    },
    config::{BasicAuth, Config},
    crypto::{KeyPair, PublicKey, Signature},
    da::{DA_INGEST_RESPONSE_MAX_BYTES_V1, publication_status},
    http::Method as HttpMethod,
};
use iroha_data_model::{
    NetworkId,
    da::{
        ingest::{DaIngestReceipt, DaIngestRequest, DaPinScopeProposalV1, DaPinScopeSignatureV1},
        types::{
            BlobClass, ExtraMetadata, FecScheme, MetadataEncryption, MetadataEntry,
            MetadataVisibility,
        },
    },
    prelude::AccountId,
    sorafs::pin_registry::StorageClass,
};
use iroha_storage_client::da::DaManifestBundle;
use norito::{
    decode_from_bytes,
    json::{Map, Value},
    to_bytes,
};
use reqwest::{
    StatusCode,
    blocking::Client as HttpClient,
    header::{ACCEPT, CONTENT_TYPE, DATE, HeaderMap, HeaderValue, LOCATION},
};
use std::{
    io::Read as _,
    mem::{Discriminant, discriminant},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use time::{OffsetDateTime, format_description::well_known::Rfc2822};
use url::Url;
const HEADER_SORA_PDP_COMMITMENT: &str = "sora-pdp-commitment";
const HEADER_API_TOKEN: &str = "x-api-token";
const HEADER_IROHA_ACCOUNT: &str = "x-iroha-account";
const HEADER_IROHA_SIGNATURE: &str = "x-iroha-signature";
const HEADER_IROHA_TIMESTAMP_MS: &str = "x-iroha-timestamp-ms";
const HEADER_IROHA_NONCE: &str = "x-iroha-nonce";
const HEADER_IROHA_PUBLIC_KEY: &str = "x-iroha-public-key";

/// Seconds by which the clock of a publisher may differ from Torii's. Torii refuses requests
/// beyond 60 by default. The rest allows for a slow answer.
const MAX_CLOCK_DIFFERENCE: u64 = 50;
/// How long an operator may take to tell its time.
const CLOCK_TIMEOUT: Duration = Duration::from_secs(5);
/// How much of an error answer is shown. A proxy can send a whole page.
const ERROR_TEXT_BYTES: u64 = 2048;

#[cfg(test)]
mod manifest_tests;
#[cfg(test)]
mod publisher_tests;

/// Why one DA submission did not complete. A live publisher repeats the exact signed
/// request after a transient failure and reports every other refusal at once.
#[derive(Debug, thiserror::Error)]
pub(super) enum DaIngestFailure {
    /// The outcome is unknown. Torii may have recorded the request before the reply was lost.
    #[error("no complete reply from Torii at {origin}: {reason}")]
    Transport { origin: String, reason: String },
    /// Torii answered with an error status.
    #[error("Torii at {origin} refused the DA submission with {status}: {reason}")]
    Refused {
        origin: String,
        status: StatusCode,
        reason: String,
    },
    /// Torii answers a submission with a JSON object. A proxy can send a page of its own.
    #[error("{origin} answered the DA submission with something that is not from Torii: {reason}")]
    Foreign { origin: String, reason: String },
    /// Torii does not accept requests whose time differs too much from its own.
    #[error(
        "the clock of this computer is {difference} the clock of Torii at {origin}, which refuses the DA submission. Correct the clock"
    )]
    Clock { origin: String, difference: String },
}

/// Seconds between two clocks in words, to be followed by the name of the other clock.
pub(super) fn clock_difference(lead: i64) -> String {
    let direction = if lead < 0 { "behind" } else { "ahead of" };
    format!("{} s {direction}", lead.unsigned_abs())
}

/// How many seconds this computer is ahead of the sender of these headers.
fn clock_lead(headers: &HeaderMap, now: SystemTime) -> Option<i64> {
    let date = OffsetDateTime::parse(headers.get(DATE)?.to_str().ok()?, &Rfc2822).ok()?;
    let now = i64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
    now.checked_sub(date.unix_timestamp())
}

/// Whether Torii would refuse requests of a publisher whose clock is this far ahead.
pub(super) fn is_wrong_clock(lead: i64) -> bool {
    lead.unsigned_abs() > MAX_CLOCK_DIFFERENCE
}

/// An error answer as one line that cannot control the terminal.
fn error_text(answer: &[u8]) -> String {
    String::from_utf8_lossy(answer)
        .split(|letter: char| letter.is_whitespace() || letter.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl DaIngestFailure {
    /// The identical request can succeed once the operator is reachable, has free capacity,
    /// or has caught up with the chain, and once the clock of this computer is right. A
    /// balancer can redirect for a while.
    fn is_transient(&self) -> bool {
        match self {
            Self::Transport { .. } | Self::Clock { .. } => true,
            Self::Refused { status, .. } => {
                matches!(
                    *status,
                    StatusCode::REQUEST_TIMEOUT
                        | StatusCode::TOO_EARLY
                        | StatusCode::TOO_MANY_REQUESTS
                ) || status.is_server_error()
                    || status.is_redirection()
            }
            Self::Foreign { .. } => false,
        }
    }

    fn causes(error: &eyre::Report) -> impl Iterator<Item = &Self> {
        error
            .chain()
            .filter_map(|cause| cause.downcast_ref::<Self>())
    }

    /// Whether any cause of `error` is worth an exact retry.
    pub(super) fn may_retry(error: &eyre::Report) -> bool {
        Self::causes(error).any(Self::is_transient)
    }

    /// Whether a proxy may have answered while Torii was away. A wrong address gives the same
    /// answers, so only an operator that has accepted media deserves another attempt.
    pub(super) fn may_come_from_a_proxy(error: &eyre::Report) -> bool {
        Self::causes(error).any(|failure| {
            matches!(
                failure,
                Self::Foreign { .. }
                    | Self::Refused {
                        status: StatusCode::NOT_FOUND,
                        ..
                    }
            )
        })
    }

    /// The status with which Torii refused a submission.
    pub(super) fn status(error: &eyre::Report) -> Option<StatusCode> {
        Self::causes(error).find_map(|failure| match failure {
            Self::Refused { status, .. } => Some(*status),
            Self::Transport { .. } | Self::Foreign { .. } | Self::Clock { .. } => None,
        })
    }

    /// What went wrong without the words, whose numbers can change with every attempt.
    pub(super) fn kind(error: &eyre::Report) -> Option<(Discriminant<Self>, Option<StatusCode>)> {
        let failure = Self::causes(error).next()?;
        Some((discriminant(failure), Self::status(error)))
    }
}

/// Blocking Torii publisher for `/v1/da/ingest`.
pub(super) struct DaPublisher {
    client: HttpClient,
    endpoint: Url,
    basic_auth: Option<BasicAuth>,
    api_token: Option<HeaderValue>,
    operator: PublicKey,
    network_id: NetworkId,
    account: AccountId,
    key_pair: KeyPair,
}
/// Receipt bundle containing Norito bytes, rendered JSON, and the typed record.
pub(super) struct DaPublisherReceipt {
    pub(super) status: String,
    pub(super) duplicate: bool,
    pub(super) bytes: Vec<u8>,
    pub(super) json: String,
    pub(super) receipt: DaIngestReceipt,
    pub(super) pin_scope: Option<DaPinScopeProposalV1>,
    pub(super) submitted_request: DaIngestRequest,
    pub(super) pdp_commitment_header: Option<String>,
}
#[derive(Debug, norito::json::JsonSerialize, norito::json::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct DaIngestResponsePayload {
    status: String,
    duplicate: bool,
    receipt: Option<DaIngestReceipt>,
    pin_scope: Option<DaPinScopeProposalV1>,
}
/// Blocking manifest adapter using the SDK's shared asynchronous transport.
pub(super) struct DaManifestFetcher {
    client: iroha::blocking::Client,
}
impl DaPublisher {
    /// Keep listener credentials local to the configured Torii origin.
    pub(super) fn new(
        config: &Config,
        endpoint_override: Option<&str>,
        operator: &PublicKey,
    ) -> Result<Self> {
        let endpoint = if let Some(url) = endpoint_override {
            Url::parse(url).wrap_err("invalid DA endpoint")?
        } else {
            config
                .torii_api_url
                .join("v1/da/ingest")
                .wrap_err("failed to derive /v1/da/ingest from torii_api_url")?
        };
        let mut client_builder = HttpClient::builder().redirect(reqwest::redirect::Policy::none());
        if !config.torii_request_timeout.is_zero() {
            client_builder = client_builder.timeout(config.torii_request_timeout);
        }
        let client = client_builder
            .build()
            .wrap_err("failed to build HTTP client for DA ingest")?;
        let (basic_auth, api_token) = if endpoint.origin() == config.torii_api_url.origin() {
            let api_token = config
                .api_token
                .as_ref()
                .map(|token| {
                    let mut header = HeaderValue::from_str(token.expose_secret())
                        .wrap_err("invalid Torii API token header")?;
                    header.set_sensitive(true);
                    Ok::<_, eyre::Report>(header)
                })
                .transpose()?;
            (config.basic_auth.clone(), api_token)
        } else {
            (None, None)
        };
        Ok(Self {
            client,
            endpoint,
            basic_auth,
            api_token,
            operator: operator.clone(),
            network_id: config.network_id,
            account: config.account.clone(),
            key_pair: config.key_pair.clone(),
        })
    }
    /// The operator's address without a path.
    pub(super) fn origin(&self) -> String {
        self.endpoint.origin().ascii_serialization()
    }

    /// How many seconds the clock of this computer is ahead of the operator's. `None` if the
    /// operator does not answer soon. Every HTTP answer carries the time, also a refusal.
    pub(super) fn clock_lead(&self) -> Option<i64> {
        let mut url = self.endpoint.clone();
        url.set_path("/health");
        url.set_query(None);
        let answer = self.client.get(url).timeout(CLOCK_TIMEOUT).send().ok()?;
        clock_lead(answer.headers(), SystemTime::now())
    }

    /// Submit the encoded request to Torii and return the finalized receipt bundle.
    ///
    /// The on-disk request format remains Norito. The HTTP route is JSON-only, so the
    /// request is decoded and rendered as canonical Norito JSON for transport. If Torii
    /// returns a durable pin scope, this method signs that exact scope and retries once.
    pub(super) fn publish(&self, request_bytes: &[u8]) -> Result<DaPublisherReceipt> {
        let request: DaIngestRequest = decode_from_bytes(request_bytes)
            .map_err(|err| eyre!("failed to decode DA ingest request: {err}"))?;
        self.publish_with_witness(request, |_| Ok(()))
    }

    /// Persist a new pin witness before the second HTTP submission so an interrupted
    /// live publisher can retry the exact witnessed request without signing again.
    pub(super) fn publish_with_witness(
        &self,
        request: DaIngestRequest,
        before_authorized_send: impl FnOnce(&DaIngestRequest) -> Result<()>,
    ) -> Result<DaPublisherReceipt> {
        let owner_matches = request.owner == self.account;
        if request.network_id != self.network_id || !owner_matches {
            return Err(eyre!(
                "DA ingest request network or owner does not match the configured canonical HTTP signer"
            ));
        }
        da_ingest_request_witness_verdict(request.verify_signatures())?;
        let first = self.publish_once(&request)?;
        let (receipt, scope) = validate_da_ingest_response(&request, &first)?;
        let (response, submitted_request) = match first.status.as_str() {
            status if status == publication_status(request.blob_class) => {
                eyre::ensure!(
                    first.duplicate || !request.pin_scope_signatures.is_empty(),
                    "Torii accepted a new DA publication without producer pin authorization"
                );
                iroha::da::verify_da_pin_receipt(&request, scope, receipt, &self.operator)?;
                (first, request)
            }
            "pending_pin_authorization" => {
                eyre::ensure!(
                    request.pin_scope_signatures.is_empty(),
                    "Torii returned pending after producer pin authorization"
                );
                let mut authorized_request = request.clone();
                iroha::da::authorize_da_pin_receipt(
                    &mut authorized_request,
                    scope,
                    receipt,
                    &self.operator,
                    self.network_id,
                    &self.account,
                    &self.key_pair,
                )?;
                before_authorized_send(&authorized_request)?;
                let retried = self.publish_once(&authorized_request)?;
                validate_da_ingest_response(&authorized_request, &retried)?;
                if retried.status != publication_status(request.blob_class) {
                    return Err(eyre!(
                        "Torii returned unexpected DA ingest status `{}` after pin authorization",
                        retried.status
                    ));
                }
                if retried.pin_scope != first.pin_scope
                    || retried.receipt != first.receipt
                    || retried.pdp_commitment_header != first.pdp_commitment_header
                {
                    return Err(eyre!(
                        "Torii changed the durable DA receipt, pin scope, or commitment header during authorization"
                    ));
                }
                (retried, authorized_request)
            }
            status => {
                return Err(eyre!(
                    "Torii returned unexpected DA ingest status `{status}`"
                ));
            }
        };
        let receipt = response
            .receipt
            .ok_or_else(|| eyre!("Torii DA ingest response is missing its receipt"))?;
        let bytes = to_bytes(&receipt)
            .map_err(|err| eyre!("failed to encode DA ingest receipt as Norito: {err}"))?;
        let json = norito::json::to_json_pretty(&receipt)
            .map_err(|err| eyre!("failed to render DA receipt JSON: {err}"))?;
        Ok(DaPublisherReceipt {
            status: response.status,
            duplicate: response.duplicate,
            bytes,
            json,
            receipt,
            pin_scope: response.pin_scope,
            submitted_request,
            pdp_commitment_header: response.pdp_commitment_header,
        })
    }

    fn publish_once(&self, request_body: &DaIngestRequest) -> Result<DaIngestResponse> {
        let (bytes, pdp_commitment_header) = iroha::client::data_availability::submit_ingest_phase(
            &self.endpoint,
            request_body,
            |endpoint, body| self.post_ingest(endpoint, body),
        )?;
        let payload: DaIngestResponsePayload =
            norito::json::from_slice(&bytes).map_err(|error| DaIngestFailure::Foreign {
                origin: self.origin(),
                reason: format!("invalid DA ingest response: {error}"),
            })?;
        Ok(DaIngestResponse {
            status: payload.status,
            duplicate: payload.duplicate,
            receipt: payload.receipt,
            pin_scope: payload.pin_scope,
            pdp_commitment_header,
        })
    }

    fn post_ingest(
        &self,
        endpoint: &Url,
        request_json: Vec<u8>,
    ) -> Result<(Vec<u8>, Option<String>)> {
        // The multipart transport can change the path, never the origin.
        eyre::ensure!(
            endpoint.origin() == self.endpoint.origin(),
            "DA upload changed the selected Torii origin"
        );
        let auth = self.canonical_auth_headers(endpoint, &request_json)?;
        let mut request = self
            .client
            .post(endpoint.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json")
            .header(HEADER_IROHA_ACCOUNT, auth.account)
            .header(HEADER_IROHA_SIGNATURE, auth.signature)
            .header(HEADER_IROHA_TIMESTAMP_MS, auth.timestamp_ms)
            .header(HEADER_IROHA_NONCE, auth.nonce)
            .header(HEADER_IROHA_PUBLIC_KEY, auth.public_key)
            .body(request_json);
        if let Some(auth) = &self.basic_auth {
            request =
                request.basic_auth(auth.web_login.as_str(), Some(auth.password.expose_secret()));
        }
        if let Some(token) = &self.api_token {
            request = request.header(HEADER_API_TOKEN, token.clone());
        }
        let origin = || self.origin();
        let foreign = |reason| DaIngestFailure::Foreign {
            origin: origin(),
            reason,
        };
        let too_large = || {
            foreign(format!(
                "it exceeds the {DA_INGEST_RESPONSE_MAX_BYTES_V1}-byte limit"
            ))
        };
        // A reqwest error can quote the URL, whose query may carry a credential.
        let response = request.send().map_err(|error| DaIngestFailure::Transport {
            origin: origin(),
            reason: format!("{:#}", eyre::Report::new(error.without_url())),
        })?;
        let status = response.status();
        if !status.is_success() {
            return Err(Self::refusal(endpoint, origin(), response).into());
        }
        let pdp_commitment_header = extract_pdp_header(response.headers())?;
        if response
            .content_length()
            .is_some_and(|length| length > DA_INGEST_RESPONSE_MAX_BYTES_V1 as u64)
        {
            return Err(too_large().into());
        }
        let read_limit = u64::try_from(DA_INGEST_RESPONSE_MAX_BYTES_V1)
            .expect("DA ingest response limit fits u64")
            .saturating_add(1);
        let mut bytes = Vec::new();
        response
            .take(read_limit)
            .read_to_end(&mut bytes)
            .map_err(|error| DaIngestFailure::Transport {
                origin: origin(),
                reason: format!("interrupted response body: {error}"),
            })?;
        if bytes.len() > DA_INGEST_RESPONSE_MAX_BYTES_V1 {
            return Err(too_large().into());
        }
        if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
            bytes.truncate(usize::try_from(ERROR_TEXT_BYTES)?);
            let mut reason = error_text(&bytes);
            if reason.is_empty() {
                reason = "the answer is empty".into();
            }
            return Err(foreign(reason).into());
        }
        Ok((bytes, pdp_commitment_header))
    }

    /// Describe an answer without success. It may come from a proxy, so nothing about its form
    /// is certain.
    fn refusal(
        endpoint: &Url,
        origin: String,
        response: reqwest::blocking::Response,
    ) -> DaIngestFailure {
        let status = response.status();
        if status == StatusCode::FORBIDDEN
            && let Some(lead) = clock_lead(response.headers(), SystemTime::now())
            && is_wrong_clock(lead)
        {
            let difference = clock_difference(lead);
            return DaIngestFailure::Clock { origin, difference };
        }
        let target = response
            .headers()
            .get(LOCATION)
            .filter(|_| status.is_redirection())
            .and_then(|target| endpoint.join(target.to_str().ok()?).ok())
            .map(|target| target.origin().ascii_serialization());
        let mut answer = Vec::new();
        // An interrupted answer still has a status.
        let complete = response
            .take(ERROR_TEXT_BYTES)
            .read_to_end(&mut answer)
            .is_ok();
        let mut reason = error_text(&answer);
        if let Some(target) = target {
            reason = format!(
                "it redirects to {target}, and signed requests do not follow. If this lasts, use the final address of the operator"
            );
        } else if reason.is_empty() && !complete {
            "the answer was interrupted".clone_into(&mut reason);
        }
        DaIngestFailure::Refused {
            origin,
            status,
            reason,
        }
    }

    fn canonical_auth_headers(&self, endpoint: &Url, body: &[u8]) -> Result<CanonicalAuthHeaders> {
        use rand::{rand_core::TryRng as _, rngs::SysRng};

        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .wrap_err("DA canonical request clock precedes the Unix epoch")?
            .as_millis()
            .try_into()
            .wrap_err("DA canonical request timestamp exceeds u64 milliseconds")?;
        let mut nonce_bytes = [0_u8; 16];
        SysRng
            .try_fill_bytes(&mut nonce_bytes)
            .map_err(|err| eyre!("DA canonical request nonce OS RNG failed: {err}"))?;
        let nonce = hex::encode(nonce_bytes);
        let message = canonical_network_request_signature_message(
            &self.network_id,
            &HttpMethod::POST,
            endpoint,
            body,
            timestamp_ms,
            &nonce,
        )
        .wrap_err("failed to build canonical DA request authentication message")?;
        let signature = Signature::try_new(self.key_pair.private_key(), &message)
            .wrap_err("failed to sign canonical DA request headers")?;
        Ok(CanonicalAuthHeaders {
            account: canonical_request_account_header_value(&self.account)
                .wrap_err("failed to encode canonical DA request account")?,
            signature: canonical_request_signature_header_value(&signature)
                .wrap_err("failed to encode canonical DA request signature")?,
            timestamp_ms: canonical_request_timestamp_header_value(timestamp_ms)
                .wrap_err("failed to encode canonical DA request timestamp")?,
            nonce,
            // The signature names its signing key, which Torii requires and
            // never derives from the account (`specs/account_id_commitment.md`
            // section 6.3).
            public_key: canonical_request_public_key_header_value(self.key_pair.public_key())
                .wrap_err("failed to encode canonical DA request public key")?,
        })
    }
}
struct CanonicalAuthHeaders {
    account: String,
    signature: String,
    timestamp_ms: String,
    nonce: String,
    public_key: String,
}
struct DaIngestResponse {
    status: String,
    duplicate: bool,
    receipt: Option<DaIngestReceipt>,
    pin_scope: Option<DaPinScopeProposalV1>,
    pdp_commitment_header: Option<String>,
}
fn validate_da_ingest_response<'a>(
    request: &DaIngestRequest,
    response: &'a DaIngestResponse,
) -> Result<(&'a DaIngestReceipt, &'a DaPinScopeProposalV1)> {
    if response.status != publication_status(request.blob_class)
        && response.status != "pending_pin_authorization"
    {
        return Err(eyre!(
            "Torii returned unexpected DA ingest status `{}`",
            response.status
        ));
    }
    let receipt = response
        .receipt
        .as_ref()
        .ok_or_else(|| eyre!("Torii DA ingest response is missing its receipt"))?;
    let scope = response
        .pin_scope
        .as_ref()
        .ok_or_else(|| eyre!("Torii DA ingest response is missing its durable pin scope"))?;
    if !scope.matches_authorization(&request.authorization()) {
        return Err(eyre!(
            "Torii DA pin scope does not match the submitted request authorization"
        ));
    }
    if !receipt.matches_request_and_pin_scope(request, scope) {
        return Err(eyre!(
            "Torii DA receipt does not match the submitted request and durable pin scope"
        ));
    }
    if let Some(header) = &response.pdp_commitment_header {
        eyre::ensure!(
            Some(iroha::da::decode_pdp_commitment_header(header)?)
                == iroha::da::receipt_pdp_commitment(receipt)?,
            "PDP header differs from signed receipt"
        );
    }
    Ok((receipt, scope))
}
/// Verify both parties' signed artifacts against the selected account and pinned operator key.
pub(super) fn authorize_pin_artifacts(
    config: &Config,
    request_path: &Path,
    response_path: &Path,
    operator: &PublicKey,
) -> Result<DaPinScopeSignatureV1> {
    use iroha_torii_shared::da::upload::{DA_UPLOAD_MAX_BYTES, DA_UPLOAD_REQUEST_MAX_BYTES};
    // The original JSON carries the entire base64 payload and the bounded Finish metadata.
    const MAX_REQUEST: usize = 4 * DA_UPLOAD_MAX_BYTES.div_ceil(3) + DA_UPLOAD_REQUEST_MAX_BYTES;
    let mut request: DaIngestRequest = norito::json::from_slice(
        &iroha_fs::read_regular(request_path, MAX_REQUEST).wrap_err("read original DA request")?,
    )
    .wrap_err("decode original DA request")?;
    let prepared: DaIngestResponsePayload = norito::json::from_slice(
        &iroha_fs::read_regular(response_path, DA_INGEST_RESPONSE_MAX_BYTES_V1)
            .wrap_err("read prepared DA response")?,
    )
    .wrap_err("decode prepared DA response")?;
    eyre::ensure!(
        prepared.status == "pending_pin_authorization",
        "DA response is not pending pin authorization"
    );
    let receipt = prepared
        .receipt
        .as_ref()
        .ok_or_else(|| eyre!("DA response is missing its receipt"))?;
    let scope = prepared
        .pin_scope
        .as_ref()
        .ok_or_else(|| eyre!("DA response is missing its pin scope"))?;
    iroha::da::authorize_da_pin_receipt(
        &mut request,
        scope,
        receipt,
        operator,
        config.network_id,
        &config.account,
        &config.key_pair,
    )?;
    request
        .pin_scope_signatures
        .into_iter()
        .find(|w| &w.signer == config.key_pair.public_key())
        .ok_or_else(|| eyre!("missing approved pin witness"))
}

fn extract_pdp_header(headers: &reqwest::header::HeaderMap) -> Result<Option<String>> {
    headers
        .get(HEADER_SORA_PDP_COMMITMENT)
        .map_or_else(|| Ok(None), |value| parse_header_value(value).map(Some))
}
fn parse_header_value(value: &HeaderValue) -> Result<String> {
    value
        .to_str()
        .map(|raw| raw.trim().to_string())
        .map_err(|err| eyre!("invalid {HEADER_SORA_PDP_COMMITMENT} header: {err}"))
}
impl DaManifestFetcher {
    pub(super) fn new(config: &Config, torii_url: Option<&str>) -> Result<Self> {
        let mut config = config.clone();
        if let Some(url) = torii_url {
            config.torii_api_url =
                Url::parse(url).wrap_err("invalid Torii base URL for DA manifest fetch")?;
        }
        Ok(Self {
            client: iroha::blocking::Client::new(config)?,
        })
    }

    pub(super) fn fetch(&self, ticket_hex: &str) -> Result<DaManifestBundle> {
        let mut ticket = [0; 32];
        hex::decode_to_slice(ticket_hex, &mut ticket)
            .wrap_err("storage ticket must be a 32-byte hex string")?;
        let response = self
            .client
            .da()
            .manifest(&iroha_data_model::da::types::StorageTicketId::new(ticket))?;
        DaManifestBundle::try_from(response)
    }
}
/// Convert a JSON metadata map into the Norito `ExtraMetadata` structure.
pub(super) fn metadata_map_to_extra(map: &Map) -> Result<ExtraMetadata> {
    let mut items = Vec::with_capacity(map.len());
    for (key, value) in map {
        let str_value = value
            .as_str()
            .ok_or_else(|| eyre!("metadata entry `{key}` must be a string"))?;
        items.push(MetadataEntry {
            key: key.clone(),
            value: str_value.as_bytes().to_vec(),
            visibility: MetadataVisibility::Public,
            encryption: MetadataEncryption::None,
        });
    }
    Ok(ExtraMetadata { items })
}
/// Parse a named blob class or a single `custom:<id>` label.
pub(super) fn parse_blob_class(label: &str) -> Result<BlobClass> {
    match label.to_ascii_lowercase().as_str() {
        "taikai_segment" => Ok(BlobClass::TaikaiSegment),
        "nexus_lane_sidecar" => Ok(BlobClass::NexusLaneSidecar),
        "governance_artifact" => Ok(BlobClass::GovernanceArtifact),
        other => {
            let suffix = other
                .strip_prefix("custom:")
                .ok_or_else(|| eyre!("unsupported blob class `{other}`"))?;
            let value = suffix
                .parse::<u16>()
                .map_err(|err| eyre!("invalid custom blob class `{label}`: {err}"))?;
            Ok(BlobClass::Custom(value))
        }
    }
}
/// Parse an erasure FEC scheme identifier.
pub(super) fn parse_fec_scheme(label: &str) -> Result<FecScheme> {
    match label.to_ascii_lowercase().as_str() {
        "rs12_10" => Ok(FecScheme::Rs12_10),
        "rswin14_10" => Ok(FecScheme::RsWin14_10),
        "rs18_14" => Ok(FecScheme::Rs18_14),
        other => {
            let suffix = other
                .strip_prefix("custom:")
                .ok_or_else(|| eyre!("unsupported FEC scheme `{other}`"))?;
            let value = suffix
                .parse::<u16>()
                .map_err(|err| eyre!("invalid custom FEC scheme `{label}`: {err}"))?;
            Ok(FecScheme::Custom(value))
        }
    }
}
/// Parse a case-insensitive storage-class name.
pub(super) fn parse_storage_class(label: &str) -> Result<StorageClass> {
    match label.to_ascii_lowercase().as_str() {
        "hot" => Ok(StorageClass::Hot),
        "warm" => Ok(StorageClass::Warm),
        "cold" => Ok(StorageClass::Cold),
        other => Err(eyre!("unsupported storage class `{other}`")),
    }
}
/// Read a producer-selected file up to the protocol limit, including when it grows after opening.
pub(super) fn read_da_input(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    eyre::ensure!(
        metadata.is_file() && metadata.len() <= limit as u64,
        "DA input {} must be a regular file of at most {limit} bytes",
        path.display()
    );
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    eyre::ensure!(
        bytes.len() <= limit,
        "DA input {} exceeds {limit} bytes",
        path.display()
    );
    Ok(bytes)
}
/// Load a Norito JSON file containing simple metadata entries.
pub(super) fn load_metadata_from_path(path: &Path) -> Result<ExtraMetadata> {
    let bytes = read_da_input(
        path,
        iroha_torii_shared::da::upload::DA_UPLOAD_REQUEST_MAX_BYTES,
    )
    .wrap_err_with(|| format!("failed to read metadata JSON `{}`", path.display()))?;
    let value: Value = norito::json::from_slice(&bytes)
        .map_err(|err| eyre!("failed to parse metadata JSON `{}`: {err}", path.display()))?;
    let map = value
        .as_object()
        .ok_or_else(|| eyre!("metadata JSON `{}` must be an object", path.display()))?;
    metadata_map_to_extra(map)
}
/// The publisher's verdict on a DA ingest request's own witnesses before it sends them. A
/// build that lacks a witness's verifier has not refused the witness, so it says that this
/// build cannot verify the signatures instead of calling them invalid.
fn da_ingest_request_witness_verdict(verdict: Result<(), iroha_crypto::Error>) -> Result<()> {
    match verdict {
        Ok(()) => Ok(()),
        Err(iroha_crypto::Error::UnsupportedImplementation(missing)) => Err(eyre!(
            "this build cannot verify the DA ingest request signatures: {missing}"
        )),
        Err(err) => Err(eyre!("DA ingest request signatures are invalid: {err}")),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::STANDARD as Base64Standard};
    use iroha::{
        crypto::{Algorithm, Hash, HashOf, Signature},
        da::{DaIngestParams, build_da_request},
        secrecy::SecretString,
    };
    use iroha_data_model::{
        NetworkId,
        block::BlockHeader,
        da::{
            ingest::DaStripeLayout,
            types::{BlobDigest, DaRentQuote, StorageTicketId},
        },
        prelude::AccountId,
        sorafs::pin_registry::ManifestDigest,
    };
    use std::{
        collections::BTreeMap,
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        thread,
    };

    fn publisher_request_fixture() -> (KeyPair, DaIngestRequest) {
        let key_pair = KeyPair::try_from_seed(vec![0x41; 32], Algorithm::Ed25519)
            .expect("derive deterministic DA publisher key");
        let network_id = NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x42; 32])),
        );
        let request = build_da_request(
            network_id,
            AccountId::new(key_pair.public_key().clone()),
            vec![0xA1, 0xB2, 0xC3],
            &DaIngestParams::default(),
            ExtraMetadata::default(),
            &key_pair,
            None,
        )
        .expect("build deterministic DA publisher request");
        (key_pair, request)
    }

    fn receipt_for_request(request: &DaIngestRequest) -> DaIngestReceipt {
        let operator = KeyPair::try_from_seed(vec![0x43; 32], Algorithm::Ed25519)
            .expect("derive deterministic receipt operator key");
        let mut store = sorafs_car::ChunkStore::with_profile(
            sorafs_car::da_payload::chunk_profile_for_request(request.chunk_size),
        );
        store.ingest_bytes(&request.payload).unwrap();
        let pdp = sorafs_car::da_payload::pdp_commitment(
            &store,
            [0x45; 32],
            iroha_torii_shared::da::sampling::compute_sample_window(request.total_size),
            1,
        )
        .unwrap();
        let mut receipt = DaIngestReceipt {
            client_blob_id: request.client_blob_id,
            lane_id: request.lane_id,
            epoch: request.epoch,
            blob_hash: request.payload_hash,
            chunk_root: BlobDigest::new(*store.por_tree().root()),
            manifest_hash: BlobDigest::new([0x45; 32]),
            storage_ticket: StorageTicketId::new([0x46; 32]),
            pdp_commitment: Some(norito::encode_canonical(&pdp).unwrap()),
            retention_policy: Default::default(),
            stripe_layout: DaStripeLayout {
                total_stripes: 1,
                shards_per_stripe: 1,
                row_parity_stripes: 0,
            },
            queued_at_unix: 1,
            rent_quote: DaRentQuote::default(),
            operator_signature: DaIngestReceipt::signature_placeholder(),
        };
        receipt.operator_signature = Signature::try_new(
            operator.private_key(),
            &receipt.operator_signing_bytes(request.sequence).unwrap(),
        )
        .unwrap();
        receipt
    }

    fn read_http_request(stream: &mut TcpStream) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut chunk = [0_u8; 4096];
        let (header_end, body_len) = loop {
            let read = stream.read(&mut chunk).expect("read mock HTTP request");
            assert_ne!(read, 0, "request ended before its headers");
            bytes.extend_from_slice(&chunk[..read]);
            let Some(header_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
                continue;
            };
            let headers = String::from_utf8_lossy(&bytes[..header_end]);
            let body_len = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().expect("content length"))
                })
                .expect("mock request content length");
            break (header_end + 4, body_len);
        };
        while bytes.len() < header_end + body_len {
            let read = stream.read(&mut chunk).expect("read mock HTTP body");
            assert_ne!(read, 0, "request ended before its body");
            bytes.extend_from_slice(&chunk[..read]);
        }
        bytes
    }

    fn spawn_ingest_server(
        response_bodies: Vec<Vec<u8>>,
    ) -> (Url, thread::JoinHandle<Vec<Vec<u8>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock DA ingest server");
        let address = listener.local_addr().expect("mock server address");
        let handle = thread::spawn(move || {
            let mut requests = Vec::with_capacity(response_bodies.len());
            for body in response_bodies {
                let (mut stream, _) = listener.accept().expect("accept DA ingest request");
                requests.push(read_http_request(&mut stream));
                write!(
                    stream,
                    "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .expect("write mock response headers");
                stream.write_all(&body).expect("write mock response body");
            }
            requests
        });
        (
            Url::parse(&format!("http://{address}/v1/da/ingest")).expect("mock endpoint URL"),
            handle,
        )
    }

    fn request_body(raw_request: &[u8]) -> &[u8] {
        let body_start = raw_request
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("HTTP header terminator")
            + 4;
        &raw_request[body_start..]
    }

    fn request_header<'a>(raw_request: &'a [u8], expected_name: &str) -> &'a str {
        let header_end = raw_request
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .expect("HTTP header terminator");
        std::str::from_utf8(&raw_request[..header_end])
            .expect("ASCII HTTP headers")
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case(expected_name)
                    .then(|| value.trim())
            })
            .unwrap_or_else(|| panic!("missing {expected_name} request header"))
    }
    #[test]
    fn read_da_input_accepts_the_limit_and_rejects_one_byte_over() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("blob");
        std::fs::write(&input, [1, 2, 3]).unwrap();
        assert_eq!(read_da_input(&input, 3).unwrap(), [1, 2, 3]);
        assert!(read_da_input(&input, 2).is_err());
    }
    #[test]
    fn blob_class_requires_a_named_class_or_one_custom_id() {
        for (name, expected) in [
            ("taikai_segment", BlobClass::TaikaiSegment),
            ("nexus_lane_sidecar", BlobClass::NexusLaneSidecar),
            ("governance_artifact", BlobClass::GovernanceArtifact),
            ("custom:42", BlobClass::Custom(42)),
        ] {
            assert_eq!(parse_blob_class(name).unwrap(), expected);
        }
        for invalid in [
            "taikai",
            "sidecar",
            "governance",
            "custom:custom:42",
            "unknown",
        ] {
            assert!(parse_blob_class(invalid).is_err(), "{invalid}");
        }
    }
    #[test]
    fn fec_scheme_requires_a_named_scheme_or_one_custom_id() {
        for (name, expected) in [
            ("rs12_10", FecScheme::Rs12_10),
            ("rswin14_10", FecScheme::RsWin14_10),
            ("rs18_14", FecScheme::Rs18_14),
            ("custom:42", FecScheme::Custom(42)),
        ] {
            assert_eq!(parse_fec_scheme(name).unwrap(), expected);
        }
        for invalid in [
            "rs12-10",
            "rswin14-10",
            "rs18-14",
            "custom:custom:42",
            "custom:65536",
        ] {
            assert!(parse_fec_scheme(invalid).is_err(), "{invalid}");
        }
    }
    #[test]
    fn metadata_map_conversion_preserves_entries() {
        let mut map = Map::new();
        map.insert("da.stream".into(), Value::from("demo"));
        map.insert("codec".into(), Value::from("av1-main"));
        let extra = metadata_map_to_extra(&map).expect("metadata");
        assert_eq!(extra.items.len(), 2);
        let by_key: BTreeMap<_, _> = extra
            .items
            .iter()
            .map(|entry| (entry.key.clone(), entry.value.clone()))
            .collect();
        assert_eq!(
            by_key.get("da.stream").map(Vec::as_slice),
            Some(&b"demo"[..])
        );
        assert_eq!(
            by_key.get("codec").map(Vec::as_slice),
            Some(&b"av1-main"[..])
        );
    }
    #[test]
    fn storage_class_is_case_insensitive() {
        assert!(matches!(
            parse_storage_class("HOT").expect("hot"),
            StorageClass::Hot
        ));
        assert!(matches!(
            parse_storage_class("warm").expect("warm"),
            StorageClass::Warm
        ));
        assert!(parse_storage_class("unknown").is_err());
    }

    #[test]
    fn taikai_custody_status_is_distinct_from_generic_da_acceptance() {
        let (_, mut request) = publisher_request_fixture();
        let mut response = DaIngestResponse {
            status: "published".to_owned(),
            duplicate: false,
            receipt: None,
            pin_scope: None,
            pdp_commitment_header: None,
        };
        assert!(
            validate_da_ingest_response(&request, &response)
                .unwrap_err()
                .to_string()
                .contains("unexpected DA ingest status")
        );
        request.blob_class = BlobClass::TaikaiSegment;
        assert!(
            validate_da_ingest_response(&request, &response)
                .unwrap_err()
                .to_string()
                .contains("missing its receipt")
        );
        response.status = "accepted".to_owned();
        assert!(
            validate_da_ingest_response(&request, &response)
                .unwrap_err()
                .to_string()
                .contains("unexpected DA ingest status")
        );
    }

    #[test]
    fn publisher_scopes_listener_credentials_to_the_configured_origin() -> Result<()> {
        // Torii answers with a JSON object. The publisher refuses anything else.
        let answers = || vec![b"{}".to_vec(); 2];
        let (primary, primary_server) = spawn_ingest_server(answers());
        let (mirror, mirror_server) = spawn_ingest_server(answers());
        let mut config = crate::fallback_config();
        config.torii_api_url = primary.join("/")?;
        config.basic_auth = Some(BasicAuth {
            web_login: "alice".parse()?,
            password: SecretString::new("secret".to_owned()),
        });
        config.api_token = Some(SecretString::new("listener-test-token".to_owned()));
        let operator = config.key_pair.public_key();
        for (url, server, local) in [
            (primary, primary_server, true),
            (mirror, mirror_server, false),
        ] {
            let publisher = DaPublisher::new(&config, Some(url.as_str()), operator)?;
            assert_eq!(
                publisher
                    .api_token
                    .as_ref()
                    .is_some_and(HeaderValue::is_sensitive),
                local
            );
            for path in ["/v1/da/ingest", "/v1/da/ingest/parts"] {
                publisher.post_ingest(&url.join(path)?, b"{}".to_vec())?;
            }
            for raw in server.join().expect("mock listener thread") {
                assert!(!request_header(&raw, HEADER_IROHA_SIGNATURE).is_empty());
                if local {
                    assert_eq!(
                        request_header(&raw, HEADER_API_TOKEN),
                        "listener-test-token"
                    );
                    assert_eq!(
                        request_header(&raw, "authorization"),
                        "Basic YWxpY2U6c2VjcmV0"
                    );
                } else {
                    let headers = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                    assert!(!headers.contains("authorization:"));
                    assert!(!headers.contains("x-api-token:"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn publisher_rejects_invalid_token_without_disclosing_it() {
        let mut config = crate::fallback_config();
        config.api_token = Some(SecretString::new("private-value\r\nX-Bad: yes".to_owned()));
        let err = DaPublisher::new(&config, None, config.key_pair.public_key())
            .err()
            .expect("header injection must fail during setup");
        assert!(err.to_string().contains("invalid Torii API token"));
        assert!(!format!("{err:?}").contains("private-value"));
    }

    #[test]
    fn publisher_uses_json_and_authorizes_pin_scope_once() {
        let (key_pair, request) = publisher_request_fixture();
        let receipt = receipt_for_request(&request);
        let scope = DaPinScopeProposalV1::new(
            iroha_data_model::da::ingest::DaPinScopeV1::new(
                &request.authorization(),
                receipt.storage_ticket,
                ManifestDigest::new(*receipt.manifest_hash.as_bytes()),
                None,
            ),
            receipt.pin_scope_commitment_digest(request.sequence),
        );
        let pending = norito::json::to_vec(&DaIngestResponsePayload {
            status: "pending_pin_authorization".to_owned(),
            duplicate: false,
            receipt: Some(receipt.clone()),
            pin_scope: Some(scope.clone()),
        })
        .expect("encode pending response");
        let accepted = norito::json::to_vec(&DaIngestResponsePayload {
            status: "accepted".to_owned(),
            duplicate: true,
            receipt: Some(receipt),
            pin_scope: Some(scope.clone()),
        })
        .expect("encode accepted response");
        let (endpoint, server) = spawn_ingest_server(vec![pending, accepted]);
        let auth_endpoint = endpoint.clone();
        let network_id = request.network_id;
        let account = request.owner.clone();
        let public_key = key_pair.public_key().clone();
        let publisher = DaPublisher {
            operator: KeyPair::try_from_seed(vec![0x43; 32], Algorithm::Ed25519)
                .unwrap()
                .public_key()
                .clone(),
            client: HttpClient::builder()
                .build()
                .expect("build mock HTTP client"),
            endpoint,
            basic_auth: Some(BasicAuth {
                web_login: "alice".parse().expect("test login"),
                password: SecretString::new("secret".to_owned()),
            }),
            api_token: None,
            network_id,
            account: account.clone(),
            key_pair,
        };

        let mut saved = None;
        let result = publisher
            .publish_with_witness(request, |witnessed| {
                saved = Some(witnessed.clone());
                Ok(())
            })
            .expect("authorize and finalize DA pin scope");
        let requests = server.join().expect("mock server thread");

        assert_eq!(requests.len(), 2, "publisher must retry exactly once");
        let mut nonces = Vec::new();
        for raw in &requests {
            let headers = String::from_utf8_lossy(raw).to_ascii_lowercase();
            assert!(headers.contains("content-type: application/json"));
            assert!(headers.contains("accept: application/json"));
            assert!(headers.contains("authorization: basic ywxpy2u6c2vjcmv0"));
            assert_eq!(
                request_header(raw, HEADER_IROHA_ACCOUNT),
                canonical_request_account_header_value(&account).expect("canonical account")
            );
            assert_eq!(
                request_header(raw, HEADER_IROHA_PUBLIC_KEY),
                canonical_request_public_key_header_value(&public_key)
                    .expect("canonical public key"),
                "a single-key owner names its signing key"
            );
            let timestamp_ms = request_header(raw, HEADER_IROHA_TIMESTAMP_MS)
                .parse::<u64>()
                .expect("canonical timestamp");
            let nonce = request_header(raw, HEADER_IROHA_NONCE);
            nonces.push(nonce.to_owned());
            let message = canonical_network_request_signature_message(
                &network_id,
                &HttpMethod::POST,
                &auth_endpoint,
                request_body(raw),
                timestamp_ms,
                nonce,
            )
            .expect("rebuild canonical request message");
            let signature_bytes = Base64Standard
                .decode(request_header(raw, HEADER_IROHA_SIGNATURE))
                .expect("decode canonical signature header");
            let signature = Signature::try_from_bytes(&signature_bytes)
                .expect("decode canonical request signature");
            signature
                .verify(&public_key, &message)
                .expect("verify canonical request signature against exact JSON body");
        }
        assert_ne!(nonces[0], nonces[1], "each attempt needs a fresh nonce");
        let first: DaIngestRequest =
            norito::json::from_slice(request_body(&requests[0])).expect("decode prepare request");
        let finalized: DaIngestRequest =
            norito::json::from_slice(request_body(&requests[1])).expect("decode final request");
        assert!(first.pin_scope_signatures.is_empty());
        assert_eq!(first.signing_digest(), finalized.signing_digest());
        assert_eq!(finalized.pin_scope_signatures.len(), 1);
        let witness = &finalized.pin_scope_signatures[0];
        witness
            .signature
            .verify(&witness.signer, &scope.signing_digest())
            .expect("verify exact pin-scope witness");
        assert_eq!(result.status, "accepted");
        assert!(result.duplicate);
        assert_eq!(result.pin_scope, Some(scope));
        assert_eq!(saved.as_ref(), Some(&finalized));
        assert_eq!(result.submitted_request, finalized);
    }

    #[test]
    fn only_a_lost_reply_or_a_busy_operator_permits_an_exact_retry() {
        let refused = |status| {
            eyre::Report::new(DaIngestFailure::Refused {
                origin: "https://torii.example.org".into(),
                status,
                reason: "reason".into(),
            })
            .wrap_err("publish fragment 7")
        };
        for status in [408, 425, 429, 500, 502, 503, 504, 507] {
            let status = StatusCode::from_u16(status).unwrap();
            assert!(DaIngestFailure::may_retry(&refused(status)), "{status}");
        }
        for status in [400, 401, 403, 404, 409, 410, 413, 422] {
            let status = StatusCode::from_u16(status).unwrap();
            assert!(!DaIngestFailure::may_retry(&refused(status)), "{status}");
            assert_eq!(
                DaIngestFailure::may_come_from_a_proxy(&refused(status)),
                status == StatusCode::NOT_FOUND,
                "{status}"
            );
        }
        assert!(!DaIngestFailure::may_retry(&eyre!("receipt signature")));

        // Nothing listens on a port whose listener is gone.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let (key_pair, request) = publisher_request_fixture();
        let publisher = DaPublisher {
            operator: key_pair.public_key().clone(),
            client: HttpClient::builder().build().unwrap(),
            endpoint: Url::parse(&format!(
                "http://{address}/v1/da/ingest?token=private-value"
            ))
            .unwrap(),
            basic_auth: None,
            api_token: None,
            network_id: request.network_id,
            account: request.owner.clone(),
            key_pair,
        };
        let error = publisher
            .publish(&to_bytes(&request).unwrap())
            .err()
            .expect("no operator is listening");
        assert!(DaIngestFailure::may_retry(&error), "{error:?}");
        assert!(!format!("{error:?}").contains("private-value"));
    }

    #[test]
    fn a_json_object_that_torii_does_not_send_is_not_its_answer() {
        let (key_pair, request) = publisher_request_fixture();
        let (endpoint, server) = spawn_ingest_server(vec![br#"{"status":"maintenance"}"#.to_vec()]);
        let publisher = DaPublisher {
            operator: key_pair.public_key().clone(),
            client: HttpClient::builder().build().unwrap(),
            endpoint,
            basic_auth: None,
            api_token: None,
            network_id: request.network_id,
            account: request.owner.clone(),
            key_pair,
        };
        let error = publisher
            .publish(&to_bytes(&request).unwrap())
            .err()
            .expect("the answer has no receipt");
        assert_eq!(server.join().unwrap().len(), 1);
        assert!(DaIngestFailure::may_come_from_a_proxy(&error), "{error:#}");
        assert!(!DaIngestFailure::may_retry(&error));
    }

    #[test]
    fn publisher_rejects_oversized_ingest_response_before_reading_body() {
        let (key_pair, request) = publisher_request_fixture();
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind oversized-response server");
        let address = listener.local_addr().expect("oversized-response address");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept DA ingest request");
            let _ = read_http_request(&mut stream);
            write!(
                stream,
                "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                DA_INGEST_RESPONSE_MAX_BYTES_V1 + 1
            )
            .expect("write oversized response headers");
        });
        let endpoint =
            Url::parse(&format!("http://{address}/v1/da/ingest")).expect("mock endpoint URL");
        let publisher = DaPublisher {
            operator: KeyPair::try_from_seed(vec![0x43; 32], Algorithm::Ed25519)
                .unwrap()
                .public_key()
                .clone(),
            client: HttpClient::builder()
                .build()
                .expect("build mock HTTP client"),
            endpoint,
            basic_auth: None,
            api_token: None,
            network_id: request.network_id,
            account: request.owner.clone(),
            key_pair,
        };

        let error = publisher
            .publish(&to_bytes(&request).expect("encode initial request"))
            .err()
            .expect("oversized response must fail before body allocation");
        server.join().expect("oversized-response server");
        assert!(error.to_string().contains("262144-byte limit"));
        assert!(DaIngestFailure::may_come_from_a_proxy(&error));
    }

    #[test]
    fn a_missing_witness_verifier_is_not_called_an_invalid_signature() {
        let missing = iroha_crypto::UnsupportedImplementation {
            algorithm: Algorithm::Gost3410_2012_256ParamSetA,
            operation: iroha_crypto::CryptoOperation::VerifySignature,
        };
        let unavailable = da_ingest_request_witness_verdict(Err(
            iroha_crypto::Error::UnsupportedImplementation(missing),
        ))
        .expect_err("a missing verifier stops the publication");
        assert_eq!(
            unavailable.to_string(),
            format!("this build cannot verify the DA ingest request signatures: {missing}")
        );
        let refused = da_ingest_request_witness_verdict(Err(iroha_crypto::Error::BadSignature))
            .expect_err("a refused witness stops the publication");
        assert!(
            refused
                .to_string()
                .starts_with("DA ingest request signatures are invalid: "),
            "{refused}"
        );
        da_ingest_request_witness_verdict(Ok(())).expect("verified witnesses publish");
    }
}
