//! Bounded signing-neutral native account, instruction and transfer codecs for browsers.

use std::{net::SocketAddr, num::NonZeroU32, time::Duration};

use axum::{
    body::Bytes,
    extract::{ConnectInfo, State},
    http::HeaderMap,
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_crypto::{Algorithm, PublicKey};
use iroha_data_model::{
    NetworkId,
    account::{AccountId, address::AccountAddress},
    asset::id::AssetId,
    isi::{InstructionBox, Transfer},
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::Quantity;

use crate::{Error, JsonBody, SharedAppState};

/// Maximum JSON request bytes before native decoding.
pub(super) const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Bounded native instruction batch input, including proof-bearing instructions.
pub(super) const MAX_INSTRUCTION_REQUEST_BYTES: usize = 1024 * 1024;
/// Complete bounded compiled artifact and reviewed argument JSON.
pub(super) const MAX_ARGUMENT_REQUEST_BYTES: usize = 6 * 1024 * 1024;
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, norito::derive::JsonDeserialize, norito::derive::JsonSerialize)]
#[norito(deny_unknown_fields)]
struct AccountInput {
    account_id: String,
    public_key_hex: String,
}

#[derive(Debug, Clone, norito::derive::JsonDeserialize, norito::derive::JsonSerialize)]
#[norito(deny_unknown_fields)]
struct TransferRequest {
    network_id: NetworkId,
    network_prefix: u16,
    authority: AccountInput,
    destination: AccountInput,
    sponsor: Option<AccountInput>,
    source_asset_holding_id: String,
    quantity: String,
    fee_payment: FeePaymentIntent,
    metadata: Metadata,
    creation_time_ms: u64,
    ttl_ms: u64,
    nonce: Option<NonZeroU32>,
}

#[derive(Debug, norito::derive::JsonSerialize)]
struct AccountRecord {
    account_id: String,
    public_key_hex: Option<String>,
    canonical_hex: String,
    account_archive_b64: String,
}

#[derive(Debug, norito::derive::JsonSerialize)]
struct TransferResponse {
    schema: &'static str,
    submitted: bool,
    network_id: NetworkId,
    network_prefix: u16,
    authority: AccountRecord,
    destination: AccountRecord,
    sponsor: Option<AccountRecord>,
    payload_b64: String,
    payload_hash_hex: String,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::AppQueryValidation {
        code: "invalid_transfer_codec_input",
        message: message.into(),
    }
}

fn account_archive(id: &AccountId) -> Result<String, Error> {
    let bytes = norito::codec::Encode::encode(id);
    if bytes.len() > 8192 {
        return Err(invalid("native account archive exceeds eight KiB"));
    }
    Ok(STANDARD.encode(bytes))
}

fn admit_account(input: &AccountInput, prefix: u16) -> Result<(AccountId, AccountRecord), Error> {
    if input.account_id.len() > 512
        || input.public_key_hex.len() != 64
        || !input
            .public_key_hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid(
            "account requires exact I105 and lowercase 32-byte Ed25519 public key",
        ));
    }
    let key_bytes = hex::decode(&input.public_key_hex).map_err(|e| invalid(e.to_string()))?;
    let key = PublicKey::from_bytes(Algorithm::Ed25519, &key_bytes)
        .map_err(|e| invalid(e.to_string()))?;
    let id = AccountId::new(key);
    let address = AccountAddress::from_account_id(&id).map_err(|e| invalid(e.to_string()))?;
    let encoded = address
        .to_i105_for_discriminant(prefix)
        .map_err(|e| invalid(e.to_string()))?;
    if encoded != input.account_id {
        return Err(invalid(
            "account literal does not match its pinned Ed25519 key and network prefix",
        ));
    }
    // Native parsing admits checksum, sentinel boundaries and controller bytes independently.
    let parsed = AccountAddress::parse_encoded(&input.account_id, Some(prefix))
        .map_err(|e| invalid(e.to_string()))?;
    let canonical_hex = address
        .canonical_hex()
        .map_err(|e| invalid(e.to_string()))?;
    if parsed.canonical_hex().map_err(|e| invalid(e.to_string()))? != canonical_hex {
        return Err(invalid("canonical account reconstruction changed identity"));
    }
    let account_archive_b64 = account_archive(&id)?;
    Ok((
        id,
        AccountRecord {
            account_id: encoded,
            public_key_hex: Some(input.public_key_hex.clone()),
            canonical_hex,
            account_archive_b64,
        },
    ))
}

fn prepare(
    request: TransferRequest,
    network_id: NetworkId,
    prefix: u16,
) -> Result<TransferResponse, Error> {
    if request.network_id != network_id || request.network_prefix != prefix {
        return Err(invalid(
            "transfer codec network identity does not match this node",
        ));
    }
    let (authority, authority_record) = admit_account(&request.authority, prefix)?;
    let (destination, destination_record) = admit_account(&request.destination, prefix)?;
    if request.source_asset_holding_id.len() > 1024 || request.quantity.len() > 156 {
        return Err(invalid("transfer asset or quantity exceeds its bound"));
    }
    let source: AssetId = request
        .source_asset_holding_id
        .parse()
        .map_err(|e| invalid(format!("invalid source asset: {e}")))?;
    if source.account() != &authority || source.to_string() != request.source_asset_holding_id {
        return Err(invalid(
            "source asset must be exact canonical holding owned by authority",
        ));
    }
    let quantity: Quantity = request
        .quantity
        .parse()
        .map_err(|e| invalid(format!("invalid quantity: {e}")))?;
    if quantity.is_zero() || quantity.to_string() != request.quantity {
        return Err(invalid(
            "quantity must be strictly positive canonical decimal text",
        ));
    }
    if request.ttl_ms == 0
        || request
            .creation_time_ms
            .checked_add(request.ttl_ms)
            .is_none()
    {
        return Err(invalid(
            "transfer lifetime must be nonzero and cannot overflow u64",
        ));
    }
    let (fee_limits, sponsor_record) = match (&request.fee_payment, &request.sponsor) {
        (FeePaymentIntent::Authority(payment), None) => (payment.charge_limits.len(), None),
        (FeePaymentIntent::Sponsor(payment), Some(input)) => {
            let (sponsor, record) = admit_account(input, prefix)?;
            if payment.program_id.sponsor != sponsor {
                return Err(invalid(
                    "fee program sponsor does not match its pinned account and key",
                ));
            }
            (payment.charge_limits.len(), Some(record))
        }
        _ => {
            return Err(invalid(
                "sponsor admission must be present exactly for sponsor-paid fees",
            ));
        }
    };
    if fee_limits > 2 || request.metadata.iter().len() > 64 {
        return Err(invalid("transfer fee or metadata exceeds its bound"));
    }
    let mut builder = TransactionBuilder::new(network_id, authority, request.fee_payment)
        .with_instructions::<InstructionBox>([Transfer::asset_quantity(
            source,
            quantity,
            destination,
        )
        .into()])
        .with_metadata(request.metadata);
    builder.set_creation_time(Duration::from_millis(request.creation_time_ms));
    builder.set_ttl(Duration::from_millis(request.ttl_ms));
    if let Some(nonce) = request.nonce {
        builder.set_nonce(nonce);
    }
    let payload = builder.into_payload().map_err(|e| invalid(e.to_string()))?;
    let builder = TransactionBuilder::from_payload(payload).map_err(|e| invalid(e.to_string()))?;
    let encoded = builder.encode_payload();
    if encoded.len() > MAX_PAYLOAD_BYTES {
        return Err(invalid("transfer payload exceeds one MiB"));
    }
    Ok(TransferResponse {
        schema: "iroha.browser_transfer_codec.v1",
        submitted: false,
        network_id,
        network_prefix: prefix,
        authority: authority_record,
        destination: destination_record,
        sponsor: sponsor_record,
        payload_b64: STANDARD.encode(encoded),
        payload_hash_hex: hex::encode(builder.payload_hash_bytes()),
    })
}

#[derive(Debug, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountAdmissionInput {
    account_id: Option<String>,
    public_key_hex: Option<String>,
}
#[derive(Debug, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountAdmissionRequest {
    network_id: NetworkId,
    network_prefix: u16,
    accounts: Vec<AccountAdmissionInput>,
}
#[derive(Debug, norito::derive::JsonSerialize)]
struct AccountAdmissionResponse {
    schema: &'static str,
    network_id: NetworkId,
    network_prefix: u16,
    accounts: Vec<AccountRecord>,
}
fn prepare_accounts(
    request: AccountAdmissionRequest,
    network_id: NetworkId,
    prefix: u16,
) -> Result<AccountAdmissionResponse, Error> {
    if request.network_id != network_id
        || request.network_prefix != prefix
        || request.accounts.is_empty()
        || request.accounts.len() > 16
    {
        return Err(invalid(
            "account admission requires this node's network identity and 1..16 accounts",
        ));
    }
    let accounts = request
        .accounts
        .into_iter()
        .map(|input| {
            let public_key_hex = match input.public_key_hex {
                Some(key) => key,
                None => {
                    let literal = input
                        .account_id
                        .as_deref()
                        .ok_or_else(|| invalid("account requires an I105 literal or public key"))?;
                    if literal.len() > 8192 {
                        return Err(invalid("account literal exceeds its bound"));
                    }
                    let address = AccountAddress::parse_encoded(literal, Some(prefix))
                        .map_err(|e| invalid(e.to_string()))?;
                    let id = address
                        .to_account_id()
                        .map_err(|e| invalid(e.to_string()))?;
                    if address
                        .to_i105_for_discriminant(prefix)
                        .map_err(|e| invalid(e.to_string()))?
                        != literal
                    {
                        return Err(invalid(
                            "account literal must use its exact native canonical I105 form",
                        ));
                    }
                    let public_key_hex = id
                        .try_signatory()
                        .filter(|key| key.algorithm() == Algorithm::Ed25519)
                        .map(|key| hex::encode(key.to_bytes().1));
                    return Ok(AccountRecord {
                        account_id: literal.to_owned(),
                        public_key_hex,
                        canonical_hex: address
                            .canonical_hex()
                            .map_err(|e| invalid(e.to_string()))?,
                        account_archive_b64: account_archive(&id)?,
                    });
                }
            };
            let account_id = match input.account_id {
                Some(literal) => literal,
                None => {
                    if public_key_hex.len() != 64
                        || !public_key_hex
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    {
                        return Err(invalid("public key requires exact lowercase Ed25519 hex"));
                    }
                    let bytes = hex::decode(&public_key_hex).map_err(|e| invalid(e.to_string()))?;
                    let key = PublicKey::from_bytes(Algorithm::Ed25519, &bytes)
                        .map_err(|e| invalid(e.to_string()))?;
                    AccountAddress::from_account_id(&AccountId::new(key))
                        .map_err(|e| invalid(e.to_string()))?
                        .to_i105_for_discriminant(prefix)
                        .map_err(|e| invalid(e.to_string()))?
                }
            };
            admit_account(
                &AccountInput {
                    account_id,
                    public_key_hex,
                },
                prefix,
            )
            .map(|(_, record)| record)
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(AccountAdmissionResponse {
        schema: "iroha.browser_accounts_codec.v1",
        network_id,
        network_prefix: prefix,
        accounts,
    })
}
/// Admit bounded native accounts without reading or mutating ledger state.
pub(super) async fn accounts_handler(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Result<Response, Error> {
    use axum::response::IntoResponse as _;
    crate::check_access(&app, &headers, Some(remote.ip()), "v1/codec/accounts").await?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(invalid("account codec request exceeds 64 KiB"));
    }
    let request = norito::json::from_slice::<AccountAdmissionRequest>(&body)
        .map_err(|e| invalid(e.to_string()))?;
    let admission = crate::acquire_query_admission(app.as_ref(), false).await?;
    let network_id = *app.state.network_id_ref();
    let prefix = iroha_data_model::account::address::chain_discriminant();
    crate::routing::run_admitted_blocking(
        admission,
        "browser account codec worker failed",
        move || {
            let mut response =
                JsonBody(prepare_accounts(request, network_id, prefix)?).into_response();
            response.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            Ok(response)
        },
    )
    .await
}

#[derive(Debug, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct InstructionRequest {
    network_id: NetworkId,
    network_prefix: u16,
    instructions: Vec<norito::json::Value>,
}
#[derive(Debug, norito::derive::JsonSerialize)]
struct InstructionResponse {
    schema: &'static str,
    network_id: NetworkId,
    network_prefix: u16,
    instruction_frames_b64: Vec<String>,
    instructions: Vec<norito::json::Value>,
}
fn prepare_instructions(
    request: InstructionRequest,
    network_id: NetworkId,
    prefix: u16,
) -> Result<InstructionResponse, Error> {
    if request.network_id != network_id
        || request.network_prefix != prefix
        || request.instructions.is_empty()
        || request.instructions.len() > 16
    {
        return Err(invalid(
            "instruction codec requires this node's network identity and 1..16 instructions",
        ));
    }
    let mut total_bytes = 0usize;
    let mut views = Vec::with_capacity(request.instructions.len());
    let instruction_frames_b64 = request
        .instructions
        .into_iter()
        .map(|instruction| {
            let frame = if let Some(encoded) = instruction.as_str() {
                let frame = STANDARD
                    .decode(encoded)
                    .map_err(|e| invalid(e.to_string()))?;
                if frame.is_empty()
                    || frame.len() > MAX_PAYLOAD_BYTES
                    || STANDARD.encode(&frame) != encoded
                {
                    return Err(invalid(
                        "instruction input frame requires bounded canonical base64",
                    ));
                }
                frame
            } else {
                let json =
                    norito::json::to_json(&instruction).map_err(|e| invalid(e.to_string()))?;
                iroha_js_codec::encode_instruction_frame(&json, prefix)
                    .map_err(|e| invalid(e.to_string()))?
            };
            let view = iroha_js_codec::decode_instruction_frame(&frame, prefix)
                .map_err(|e| invalid(e.to_string()))?;
            let projection = norito::json::from_str::<norito::json::Value>(&view)
                .map_err(|e| invalid(e.to_string()))?;
            // The native public JSON projection must reconstruct these exact canonical bytes.
            if iroha_js_codec::encode_instruction_frame(&view, prefix)
                .map_err(|e| invalid(e.to_string()))?
                != frame
            {
                return Err(invalid(
                    "instruction projection changed its exact native frame",
                ));
            }
            views.push(projection);
            total_bytes = total_bytes
                .checked_add(frame.len())
                .ok_or_else(|| invalid("instruction frame length overflow"))?;
            if total_bytes > MAX_PAYLOAD_BYTES {
                return Err(invalid("instruction batch exceeds one MiB"));
            }
            Ok(STANDARD.encode(frame))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(InstructionResponse {
        schema: "iroha.browser_instructions_codec.v1",
        network_id,
        network_prefix: prefix,
        instruction_frames_b64,
        instructions: views,
    })
}
/// Encode a bounded native instruction batch without signing, submitting or reading ledger state.
pub(super) async fn instructions_handler(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Result<Response, Error> {
    use axum::response::IntoResponse as _;
    crate::check_access(&app, &headers, Some(remote.ip()), "v1/codec/instructions").await?;
    if body.len() > MAX_INSTRUCTION_REQUEST_BYTES {
        return Err(invalid("instruction codec request exceeds one MiB"));
    }
    let admission = crate::acquire_query_admission(app.as_ref(), false).await?;
    let network_id = *app.state.network_id_ref();
    let prefix = iroha_data_model::account::address::chain_discriminant();
    crate::routing::run_admitted_blocking(
        admission,
        "browser instruction codec worker failed",
        move || {
            let request = norito::json::from_slice::<InstructionRequest>(&body)
                .map_err(|e| invalid(e.to_string()))?;
            let mut response =
                JsonBody(prepare_instructions(request, network_id, prefix)?).into_response();
            response.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            Ok(response)
        },
    )
    .await
}

#[derive(Debug, Clone, norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct ArgumentRequest {
    network_id: NetworkId,
    network_prefix: u16,
    code_b64: String,
    code_hash_hex: String,
    entrypoint: String,
    payload: Option<norito::json::Value>,
}
#[derive(Debug, norito::derive::JsonSerialize)]
struct ArgumentResponse {
    schema: &'static str,
    network_id: NetworkId,
    network_prefix: u16,
    code_hash_hex: String,
    entrypoint: String,
    payload: Option<norito::json::Value>,
    argument_record_b64: Option<String>,
    argument_schema_b64: Option<String>,
}
fn prepare_arguments(
    request: ArgumentRequest,
    network_id: NetworkId,
    prefix: u16,
) -> Result<ArgumentResponse, Error> {
    if request.network_id != network_id
        || request.network_prefix != prefix
        || request.code_b64.len() > 5_592_408
        || request.entrypoint.is_empty()
        || request.entrypoint.len() > 256
        || request.entrypoint.trim() != request.entrypoint
        || request.code_hash_hex.len() != 64
        || !request
            .code_hash_hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid(
            "argument codec requires the selected network, bounded artifact, exact code hash and entrypoint",
        ));
    }
    let artifact = STANDARD
        .decode(&request.code_b64)
        .map_err(|e| invalid(e.to_string()))?;
    if artifact.len() > 4 * 1024 * 1024
        || STANDARD.encode(&artifact) != request.code_b64
        || hex::encode(iroha_data_model::smart_contract::contract_code_hash(&artifact).as_ref())
            != request.code_hash_hex
    {
        return Err(invalid(
            "contract artifact does not match its exact canonical base64 and pinned code hash",
        ));
    }
    let metadata = ivm::ProgramMetadata::parse(&artifact).map_err(|e| invalid(e.to_string()))?;
    let interface = metadata
        .contract_interface
        .ok_or_else(|| invalid("contract artifact requires its native embedded interface"))?;
    let entrypoint = interface
        .entrypoints
        .iter()
        .find(|item| item.name == request.entrypoint)
        .ok_or_else(|| invalid("entrypoint is absent from the exact compiled artifact"))?;
    let (argument_record_b64, argument_schema_b64) =
        match (&entrypoint.argument_schema, &request.payload) {
            (None, None) => (None, None),
            (Some(schema), Some(payload)) => {
                if norito::json::to_vec(payload)
                    .map_err(|e| invalid(e.to_string()))?
                    .len()
                    > 64 * 1024
                {
                    return Err(invalid("reviewed contract argument JSON exceeds 64 KiB"));
                }
                let bytes = ivm::encode_argument_record_from_json(
                    schema,
                    &iroha_primitives::json::Json::from(payload.clone()),
                )
                .map_err(|e| invalid(e.to_string()))?;
                let schema_bytes =
                    norito::encode_canonical(schema).map_err(|e| invalid(e.to_string()))?;
                if bytes.len() > MAX_PAYLOAD_BYTES || schema_bytes.len() > 64 * 1024 {
                    return Err(invalid(
                        "native contract argument record or schema exceeds its bound",
                    ));
                }
                (
                    Some(STANDARD.encode(bytes)),
                    Some(STANDARD.encode(schema_bytes)),
                )
            }
            _ => {
                return Err(invalid(
                    "reviewed payload presence does not match the exact compiled entrypoint schema",
                ));
            }
        };
    Ok(ArgumentResponse {
        schema: "iroha.browser_arguments_codec.v1",
        network_id,
        network_prefix: prefix,
        code_hash_hex: request.code_hash_hex,
        entrypoint: request.entrypoint,
        payload: request.payload,
        argument_record_b64,
        argument_schema_b64,
    })
}
/// Admit schema-bound native arguments from a pinned compiled artifact without ledger reads or mutation.
pub(super) async fn arguments_handler(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Result<Response, Error> {
    use axum::response::IntoResponse as _;
    crate::check_access(&app, &headers, Some(remote.ip()), "v1/codec/arguments").await?;
    if body.len() > MAX_ARGUMENT_REQUEST_BYTES {
        return Err(invalid("argument codec request exceeds six MiB"));
    }
    let admission = crate::acquire_query_admission(app.as_ref(), false).await?;
    let network_id = *app.state.network_id_ref();
    let prefix = iroha_data_model::account::address::chain_discriminant();
    crate::routing::run_admitted_blocking(
        admission,
        "browser argument codec worker failed",
        move || {
            let request = norito::json::from_slice::<ArgumentRequest>(&body)
                .map_err(|e| invalid(e.to_string()))?;
            let mut response =
                JsonBody(prepare_arguments(request, network_id, prefix)?).into_response();
            response.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            Ok(response)
        },
    )
    .await
}

/// Encode one fixed native transfer without signing, submitting or reading ledger state.
pub(super) async fn handler(
    State(app): State<SharedAppState>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    body: Bytes,
) -> Result<Response, Error> {
    use axum::response::IntoResponse as _;
    crate::check_access(&app, &headers, Some(remote.ip()), "v1/codec/transfer").await?;
    if body.len() > MAX_REQUEST_BYTES {
        return Err(invalid("transfer codec request exceeds 64 KiB"));
    }
    let request =
        norito::json::from_slice::<TransferRequest>(&body).map_err(|e| invalid(e.to_string()))?;
    let admission = crate::acquire_query_admission(app.as_ref(), false).await?;
    let network_id = *app.state.network_id_ref();
    let prefix = iroha_data_model::account::address::chain_discriminant();
    crate::routing::run_admitted_blocking(
        admission,
        "browser transfer codec worker failed",
        move || {
            let mut response = JsonBody(prepare(request, network_id, prefix)?).into_response();
            response.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                axum::http::HeaderValue::from_static("no-store"),
            );
            Ok(response)
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn account(seed: u8, prefix: u16) -> AccountInput {
        let pair = iroha_crypto::KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        let id = AccountId::new(pair.public_key().clone());
        let address = AccountAddress::from_account_id(&id).expect("native address");
        AccountInput {
            account_id: address.to_i105_for_discriminant(prefix).expect("I105"),
            public_key_hex: hex::encode(pair.public_key().to_bytes().1),
        }
    }
    #[test]
    fn account_admission_binds_both_key_and_network() {
        let mut input = account(1, 753);
        assert!(admit_account(&input, 753).is_ok());
        assert!(admit_account(&input, 369).is_err());
        input.public_key_hex = account(2, 753).public_key_hex;
        assert!(admit_account(&input, 753).is_err());
    }
    #[test]
    fn native_multisig_and_instruction_codec_match_golden() {
        let _prefix = iroha_data_model::account::address::ChainDiscriminantGuard::enter(753);
        let fixture: norito::json::Value = norito::json::from_str(include_str!(
            "../../../fixtures/norito_rpc/browser_accounts_instructions_codec_v1.json"
        ))
        .expect("golden");
        let original = request();
        let literal = fixture
            .get("multisig")
            .expect("multisig")
            .get("account_id")
            .expect("literal")
            .as_str()
            .expect("literal text");
        let admitted = prepare_accounts(
            AccountAdmissionRequest {
                network_id: original.network_id,
                network_prefix: 753,
                accounts: vec![AccountAdmissionInput {
                    account_id: Some(literal.into()),
                    public_key_hex: None,
                }],
            },
            original.network_id,
            753,
        )
        .expect("native multisig admission");
        let record: norito::json::Value = norito::json::from_str(
            &norito::json::to_json(&admitted.accounts[0]).expect("record JSON"),
        )
        .expect("record");
        assert_eq!(&record, fixture.get("multisig").expect("golden record"));
        let response = prepare_instructions(
            InstructionRequest {
                network_id: original.network_id,
                network_prefix: 753,
                instructions: vec![fixture.get("instruction").expect("instruction").clone()],
            },
            original.network_id,
            753,
        )
        .expect("native instruction");
        assert_eq!(
            response.instruction_frames_b64[0],
            fixture
                .get("instruction_frame_b64")
                .expect("frame")
                .as_str()
                .expect("frame text")
        );
        assert_eq!(
            response.instructions[0],
            fixture
                .get("instruction")
                .expect("native semantic projection")
                .clone()
        );
        let projected = prepare_instructions(
            InstructionRequest {
                network_id: original.network_id,
                network_prefix: 753,
                instructions: vec![norito::json::Value::String(
                    response.instruction_frames_b64[0].clone(),
                )],
            },
            original.network_id,
            753,
        )
        .expect("native frame projection");
        assert_eq!(
            projected.instruction_frames_b64,
            response.instruction_frames_b64
        );
        assert_eq!(projected.instructions, response.instructions);
        assert!(
            prepare_accounts(
                AccountAdmissionRequest {
                    network_id: original.network_id,
                    network_prefix: 369,
                    accounts: vec![AccountAdmissionInput {
                        account_id: Some(literal.into()),
                        public_key_hex: None
                    }]
                },
                original.network_id,
                753
            )
            .is_err()
        );
        assert!(
            prepare_instructions(
                InstructionRequest {
                    network_id: original.network_id,
                    network_prefix: 753,
                    instructions: vec![
                        norito::json::from_str(r#"{"UnknownInstruction":{}}"#).expect("JSON")
                    ]
                },
                original.network_id,
                753
            )
            .is_err()
        );
    }
    fn request() -> TransferRequest {
        let authority = account(1, 753);
        let destination = account(12, 753);
        TransferRequest {
            network_id:
                "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
                    .parse()
                    .expect("network"),
            network_prefix: 753,
            source_asset_holding_id: format!(
                "62Fk4FPcMuLvW5QjDGNF2a4jAmjM#{}",
                authority.account_id
            ),
            authority,
            destination,
            sponsor: None,
            quantity: "1.25".into(),
            fee_payment: norito::json::from_str(
                r#"{"payer":"authority","value":{"charge_limits":[],"gas_limit":null}}"#,
            )
            .expect("fee"),
            metadata: norito::json::from_str(
                r#"{"memo":"browser","nested":[true,null,{"order":2}]}"#,
            )
            .expect("metadata"),
            creation_time_ms: 1_700_000_000_000,
            ttl_ms: 5_000,
            nonce: NonZeroU32::new(42),
        }
    }
    #[test]
    fn native_transfer_fixture_matches_browser_contract() {
        let _prefix = iroha_data_model::account::address::ChainDiscriminantGuard::enter(753);
        let request = request();
        let request_json = norito::json::to_json(&request).expect("request JSON");
        let response = prepare(request.clone(), request.network_id, 753).expect("native transfer");
        let response_json = norito::json::to_json(&response).expect("response JSON");
        let fixture = format!("{{\"request\":{request_json},\"response\":{response_json}}}\n");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/norito_rpc/browser_transfer_codec_v1.json");
        if std::env::var_os("UPDATE_BROWSER_TRANSFER_CODEC_FIXTURE").is_some() {
            std::fs::write(&path, &fixture).expect("write fixture");
        }
        assert_eq!(
            std::fs::read_to_string(path).expect("native browser fixture"),
            fixture
        );
        let bytes = STANDARD.decode(response.payload_b64).expect("base64");
        let builder = TransactionBuilder::decode_payload(&bytes).expect("native payload decode");
        assert_eq!(
            hex::encode(builder.payload_hash_bytes()),
            response.payload_hash_hex
        );
    }
    #[test]
    fn sponsored_native_transfer_matches_golden() {
        let _prefix = iroha_data_model::account::address::ChainDiscriminantGuard::enter(753);
        let fixture: norito::json::Value = norito::json::from_str(include_str!(
            "../../../fixtures/norito_rpc/browser_transfer_sponsor_codec_v1.json"
        ))
        .expect("fixture");
        let input: TransferRequest =
            norito::json::from_value(fixture.get("request").expect("request").clone())
                .expect("native request");
        let response =
            prepare(input.clone(), input.network_id, 753).expect("sponsored native transfer");
        let value: norito::json::Value =
            norito::json::from_str(&norito::json::to_json(&response).expect("response JSON"))
                .expect("response");
        assert_eq!(&value, fixture.get("response").expect("response golden"));
    }
    #[test]
    fn native_arguments_bind_exact_artifact_entrypoint_and_reviewed_json() {
        let fixture: norito::json::Value = norito::json::from_str(
            &std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../fixtures/norito_rpc/browser_arguments_codec_v1.json"),
            )
            .expect("native compiled argument golden"),
        )
        .expect("golden JSON");
        let input: ArgumentRequest =
            norito::json::from_value(fixture.get("request").expect("request").clone())
                .expect("native request");
        let response = prepare_arguments(input.clone(), input.network_id, 753)
            .expect("native argument admission");
        let actual: norito::json::Value =
            norito::json::from_str(&norito::json::to_json(&response).expect("response JSON"))
                .expect("response");
        assert_eq!(&actual, fixture.get("response").expect("native golden"));
        let mut changed = input.clone();
        changed.network_prefix = 369;
        assert!(prepare_arguments(changed, input.network_id, 753).is_err());
        let mut changed = input.clone();
        changed.code_hash_hex = "00".repeat(32);
        assert!(prepare_arguments(changed, input.network_id, 753).is_err());
        let mut changed = input.clone();
        changed.entrypoint = "unreviewed_entrypoint".into();
        assert!(prepare_arguments(changed, input.network_id, 753).is_err());
        let mut changed = input.clone();
        changed.payload = None;
        assert!(prepare_arguments(changed, input.network_id, 753).is_err());
        let mut changed = input.clone();
        changed.payload = Some(norito::json::from_str(r#"{"unknown":true}"#).expect("JSON"));
        assert!(prepare_arguments(changed, input.network_id, 753).is_err());
        let mut changed = input.clone();
        changed.code_b64.push('=');
        assert!(prepare_arguments(changed, input.network_id, 753).is_err());
    }
    #[test]
    fn transfer_rejects_changed_intent_and_invalid_lifetime() {
        let _prefix = iroha_data_model::account::address::ChainDiscriminantGuard::enter(753);
        let original = request();
        let mut changed = original.clone();
        changed.network_prefix = 369;
        assert!(prepare(changed, original.network_id, 753).is_err());
        let mut changed = original.clone();
        changed.authority = original.destination.clone();
        assert!(prepare(changed, original.network_id, 753).is_err());
        let mut changed = original.clone();
        changed.quantity = "1.250".into();
        assert!(prepare(changed, original.network_id, 753).is_err());
        let mut changed = original.clone();
        changed.ttl_ms = 0;
        assert!(prepare(changed, original.network_id, 753).is_err());
        let mut changed = original.clone();
        changed.creation_time_ms = u64::MAX;
        assert!(prepare(changed, original.network_id, 753).is_err());
    }
    #[test]
    fn json_rejects_private_keys_and_unknown_fields() {
        let body = norito::json::to_json(&request()).expect("JSON");
        let secret_body = format!("{{\"private_key_hex\":\"secret\",{}", &body[1..]);
        assert!(norito::json::from_str::<TransferRequest>(&secret_body).is_err());
        let nested_secret = body.replace(
            "\"public_key_hex\":",
            "\"private_key_hex\":\"secret\",\"public_key_hex\":",
        );
        assert!(norito::json::from_str::<TransferRequest>(&nested_secret).is_err());
    }
}
