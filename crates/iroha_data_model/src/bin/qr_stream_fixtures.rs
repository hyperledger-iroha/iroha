//! Regenerate QR stream fixtures shared across SDKs.
//!
//! Run with `cargo run -p iroha_data_model --features test-fixtures --bin qr_stream_fixtures`
//! to refresh `fixtures/qr_stream/*.json`. Use `--check` to verify fixtures are up to date.

use std::{env, error::Error, fs, path::Path};

use hex::encode;
use iroha_data_model::qr_stream::{QrPayloadKind, QrStreamEncoder, QrStreamOptions};
use norito::{derive::JsonSerialize, json};

const BASIC_FIXTURE_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/qr_stream/qr_stream_basic.json"
);
const PARITY_FIXTURE_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/qr_stream/qr_stream_parity.json"
);

// Keep the published JSON field order when pretty-printing these SDK fixtures.
#[derive(JsonSerialize)]
struct Fixture {
    fixture_version: u8,
    payload_hex: String,
    options: FixtureOptions,
    envelope_hex: String,
    frames: Vec<FixtureFrame>,
}

#[derive(JsonSerialize)]
struct FixtureOptions {
    chunk_size: u16,
    parity_group: u8,
    payload_kind: &'static str,
}

#[derive(JsonSerialize)]
struct FixtureFrame {
    kind: &'static str,
    bytes_hex: String,
}

fn main() -> Result<(), Box<dyn Error>> {
    let check_only = env::args().any(|arg| arg == "--check");
    for (path, fixture) in published_fixtures()? {
        write_fixture(path, &fixture, check_only)?;
    }
    Ok(())
}

fn published_fixtures() -> Result<[(&'static str, Fixture); 2], Box<dyn Error>> {
    let basic_payload = b"iroha-qr-stream-basic-v1".to_vec();
    let parity_payload = b"Iroha QR stream parity fixture payload v1. ".repeat(6);

    let basic = build_fixture(
        &basic_payload,
        200,
        0,
        QrPayloadKind::OfflineReceiveChallengeV2,
    )?;
    let parity = build_fixture(
        &parity_payload,
        180,
        3,
        QrPayloadKind::OfflinePaymentTokenV2,
    )?;

    Ok([(BASIC_FIXTURE_PATH, basic), (PARITY_FIXTURE_PATH, parity)])
}

fn build_fixture(
    payload: &[u8],
    chunk_size: u16,
    parity_group: u8,
    payload_kind: QrPayloadKind,
) -> Result<Fixture, Box<dyn Error>> {
    let options = QrStreamOptions {
        chunk_size,
        parity_group,
        payload_kind,
        ..QrStreamOptions::default()
    };
    let (envelope, frames) = QrStreamEncoder::encode_frames(payload, options)?;
    let frames_value = frames
        .into_iter()
        .map(|frame| {
            let kind = match frame.kind {
                iroha_data_model::qr_stream::QrStreamFrameKind::Header => "header",
                iroha_data_model::qr_stream::QrStreamFrameKind::Data => "data",
                iroha_data_model::qr_stream::QrStreamFrameKind::Parity => "parity",
            };
            FixtureFrame {
                kind,
                bytes_hex: encode(frame.encode()),
            }
        })
        .collect::<Vec<_>>();

    let payload_kind_label = match payload_kind {
        QrPayloadKind::OfflineReceiveChallengeV2 => "offline_receive_challenge_v2",
        QrPayloadKind::OfflinePaymentTokenV2 => "offline_payment_token_v2",
        QrPayloadKind::OfflineReceiptAckV2 => "offline_receipt_ack_v2",
        QrPayloadKind::Unspecified => "unspecified",
    };

    Ok(Fixture {
        fixture_version: 1,
        payload_hex: encode(payload),
        options: FixtureOptions {
            chunk_size,
            parity_group,
            payload_kind: payload_kind_label,
        },
        envelope_hex: encode(envelope.encode()),
        frames: frames_value,
    })
}

fn write_fixture(path: &str, value: &Fixture, check_only: bool) -> Result<(), Box<dyn Error>> {
    let rendered = json::to_string_pretty(value)?;
    if check_only {
        let existing = fs::read_to_string(path)?;
        if existing.trim() != rendered.trim() {
            return Err(format!(
                "fixture {} is stale; run cargo run -p iroha_data_model --features test-fixtures --bin qr_stream_fixtures",
                path
            )
            .into());
        }
        return Ok(());
    }
    if let Some(parent) = Path::new(path).parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{rendered}\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_and_parity_outputs_match_the_published_sdk_fixtures() -> Result<(), Box<dyn Error>> {
        for (path, fixture) in published_fixtures()? {
            write_fixture(path, &fixture, true)?;
            assert_eq!(
                fs::read_to_string(path)?,
                format!("{}\n", json::to_string_pretty(&fixture)?)
            );
        }
        Ok(())
    }
}
