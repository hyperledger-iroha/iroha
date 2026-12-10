//! Check the account-authenticated registration draft before releasing it to the signer.

use std::{
    io::Read as _,
    time::{SystemTime, UNIX_EPOCH},
};

use eyre::{Result, ensure, eyre};
use iroha::{
    client::{
        Client, canonical_network_request_signature_message,
        canonical_request_account_header_value, canonical_request_public_key_header_value,
        canonical_request_signature_header_value, canonical_request_timestamp_header_value,
    },
    config::HttpTransportPolicy,
};
use iroha_crypto::Signature;
use iroha_data_model::{
    governance::anonymous_ballot::RegisterParliamentCredentialV1,
    isi::{InstructionBox, framed_instruction_payload},
};
use iroha_torii_shared::parliament_api::ParliamentInstructionDraftV1;
use rand::{TryRng as _, rngs::SysRng};

pub(super) fn verify_draft(
    client: &Client,
    registration: &RegisterParliamentCredentialV1,
) -> Result<InstructionBox> {
    let body = norito::json::to_vec(registration)?;
    let mut url = client.endpoint().clone();
    url.path_segments_mut()
        .map_err(|()| eyre!("invalid Torii base URL"))?
        .pop_if_empty()
        .extend(["v1", "gov", "anonymous-parliament", "credentials", "draft"]);
    let mut nonce = [0u8; 16];
    SysRng
        .try_fill_bytes(&mut nonce)
        .map_err(|err| eyre!("generating request nonce: {err}"))?;
    let nonce = hex::encode(nonce);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    let msg = canonical_network_request_signature_message(
        client.network_id(),
        &reqwest::Method::POST,
        &url,
        &body,
        ms,
        &nonce,
    )?;
    let sig = Signature::try_new(client.key_pair().private_key(), &msg)?;
    let mut builder =
        iroha::http::tls::configure_blocking_client(reqwest::blocking::Client::builder())
            .redirect(reqwest::redirect::Policy::none());
    if client.http_transport_policy() == HttpTransportPolicy::DirectLoopback {
        builder = builder.no_proxy();
    }
    let mut request = builder.build()?.post(url);
    if !client.torii_request_timeout().is_zero() {
        request = request.timeout(client.torii_request_timeout());
    }
    for (name, value) in client.headers() {
        if !is_reserved_draft_header(name) {
            request = request.header(name, value);
        }
    }
    let mut request = request
        .header(
            "X-Iroha-Account",
            canonical_request_account_header_value(client.account())?,
        )
        .header(
            "X-Iroha-Signature",
            canonical_request_signature_header_value(&sig)?,
        )
        .header(
            "X-Iroha-Timestamp-Ms",
            canonical_request_timestamp_header_value(ms)?,
        )
        .header("X-Iroha-Nonce", nonce)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json");
    if let Some(public_key) = draft_public_key_header(client)? {
        request = request.header("X-Iroha-Public-Key", public_key);
    }
    let response = request.body(body).send()?;
    ensure!(
        response.status() == reqwest::StatusCode::OK,
        "credential draft returned HTTP {}",
        response.status()
    );
    let instruction: InstructionBox = registration.clone().into();
    let (wire_id, payload) = framed_instruction_payload(&instruction)
        .ok_or_else(|| eyre!("unregistered credential instruction"))?;
    let limit = payload.len() * 2 + 4096;
    let mut bytes = Vec::new();
    response.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "credential draft response exceeds bound"
    );
    check_frame(wire_id, &payload, &bytes)?;
    Ok(instruction)
}

/// Headers the draft request sets itself; a configured copy is dropped.
fn is_reserved_draft_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "x-iroha-account"
            | "x-iroha-signature"
            | "x-iroha-timestamp-ms"
            | "x-iroha-nonce"
            | "x-iroha-witness"
            | "x-iroha-public-key"
            | "content-type"
            | "accept"
    )
}

/// The signing key a single-key account names (`specs/account_id_commitment.md` section 6.3),
/// as the Rust client sends it; a multisig account sends none. Torii treats the header as
/// optional until the cutover.
fn draft_public_key_header(client: &Client) -> Result<Option<String>> {
    if client.account().class() == iroha_data_model::account::AccountClass::SingleKey {
        Ok(Some(canonical_request_public_key_header_value(
            client.key_pair().public_key(),
        )?))
    } else {
        Ok(None)
    }
}

fn check_frame(wire_id: &str, payload: &[u8], response: &[u8]) -> Result<()> {
    let draft: ParliamentInstructionDraftV1 = norito::json::from_slice(response)?;
    ensure!(
        draft.wire_id == wire_id && draft.payload_hex == hex::encode(payload),
        "Torii credential draft differs from local public registration"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_names_the_single_key_signer_and_drops_configured_copies() -> Result<()> {
        let client = Client::builder(crate::fallback_config()).build()?;
        assert_eq!(
            draft_public_key_header(&client)?,
            Some(canonical_request_public_key_header_value(
                client.key_pair().public_key()
            )?)
        );
        for name in [
            "X-Iroha-Public-Key",
            "x-iroha-public-key",
            "X-Iroha-Witness",
            "X-Iroha-Signature",
        ] {
            assert!(
                is_reserved_draft_header(name),
                "{name} must not be forwarded"
            );
        }
        assert!(!is_reserved_draft_header("X-Request-Id"));
        Ok(())
    }

    #[test]
    fn draft_must_reproduce_the_local_registration_byte_for_byte() -> Result<()> {
        let input = ParliamentInstructionDraftV1 {
            wire_id: RegisterParliamentCredentialV1::WIRE_ID.into(),
            payload_hex: "01abef".into(),
        };
        let response = norito::json::to_vec(&input)?;
        check_frame(
            RegisterParliamentCredentialV1::WIRE_ID,
            &[1, 0xab, 0xef],
            &response,
        )?;
        assert!(check_frame("another.instruction", &[1, 0xab, 0xef], &response).is_err());
        assert!(
            check_frame(
                RegisterParliamentCredentialV1::WIRE_ID,
                &[1, 0xab, 0xff],
                &response
            )
            .is_err()
        );
        Ok(())
    }
}
