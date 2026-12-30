//! Unsigned, network-bound payment requests. See `specs/payment_qr.md`.
//!
//! A scan only prefills a wallet review. Check the selected asset's precision,
//! recipient, scope and amount before obtaining the payer's authorization.

use std::fmt::{self, Write as _};

use super::{EcLevel, QrCode, QrError, Segment};
use iroha_data_model::{
    NetworkId,
    account::commitment::{ACCOUNT_ID_LEN, AccountIdBytes},
    asset::AssetDefinitionId,
    prelude::Quantity,
};
use norito::{
    core::hardware_crc64,
    derive::{JsonDeserialize, JsonSerialize},
    json,
};

const TAG: &[u8; 5] = b"IPAY\x01";
const ACCOUNT_START: usize = TAG.len() + 32;
const FIELDS_START: usize = ACCOUNT_START + ACCOUNT_ID_LEN;
const CRC_LEN: usize = 8;
const MAX_BYTES: usize = 512;

/// Payment details. For an address alone, share the plain I105 literal.
#[derive(Clone, Debug, Default, Eq, PartialEq, JsonDeserialize, JsonSerialize)]
#[norito(deny_unknown_fields)]
pub struct PaymentFields {
    /// Positive quantity in the requested asset, if a specific amount was requested.
    #[norito(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<Quantity>,
    /// Canonical token definition. The payer selects their own balance bucket.
    #[norito(
        default,
        rename = "assetDefinitionId",
        skip_serializing_if = "Option::is_none"
    )]
    pub asset_definition_id: Option<AssetDefinitionId>,
    /// Optional untrusted display text, up to 128 UTF-8 bytes.
    #[norito(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A wallet payment request with its exact deployment and destination.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaymentQrV1 {
    /// Genesis-derived network identity.
    pub network_id: NetworkId,
    /// Complete canonical destination I105 literal.
    pub account_id: String,
    /// Requested payment details.
    pub fields: PaymentFields,
}

/// Refusal of a payment request before wallet review.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaymentQrError {
    /// Invalid numeric groups, length, checksum, tag or version.
    InvalidFrame,
    /// The request belongs to a different deployment.
    WrongNetwork,
    /// Invalid account or an address for a different chain discriminant.
    InvalidAccount,
    /// Missing, invalid, ambiguous or noncanonical details.
    InvalidFields,
    /// The QR renderer could not construct the symbol.
    Render(QrError),
}

impl fmt::Display for PaymentQrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidFrame => "invalid payment QR frame",
            Self::WrongNetwork => "payment QR network mismatch",
            Self::InvalidAccount => "invalid payment QR destination",
            Self::InvalidFields => "invalid payment QR details",
            Self::Render(error) => return error.fmt(f),
        })
    }
}

impl std::error::Error for PaymentQrError {}

impl PaymentFields {
    fn canonical_json(&self) -> Result<String, PaymentQrError> {
        if self.asset_definition_id.is_none() && self.description.is_none() {
            return Err(PaymentQrError::InvalidFields);
        }
        if let Some(amount) = &self.amount
            && (amount.is_zero() || self.asset_definition_id.is_none())
        {
            return Err(PaymentQrError::InvalidFields);
        }
        if let Some(text) = &self.description {
            let forbidden = |c: char| {
                c.is_control()
                    || matches!(
                        c,
                        '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                    )
            };
            if text.is_empty() || text.len() > 128 || text.chars().any(forbidden) {
                return Err(PaymentQrError::InvalidFields);
            }
        }
        let text = json::to_json(self).map_err(|_| PaymentQrError::InvalidFields)?;
        if FIELDS_START + text.len() + CRC_LEN > MAX_BYTES {
            return Err(PaymentQrError::InvalidFrame);
        }
        Ok(text)
    }
}

impl PaymentQrV1 {
    /// Generate the complete scanner text for a numeric QR at level M.
    ///
    /// # Errors
    /// Refuses a destination outside the configured prefix or invalid payment details.
    pub fn encode(&self, chain_discriminant: u16) -> Result<String, PaymentQrError> {
        // Six sentinel bytes and at most 66 three-byte I105 symbols.
        if self.account_id.len() > 6 + 66 * 3 {
            return Err(PaymentQrError::InvalidAccount);
        }
        let id = AccountIdBytes::from_i105_for_discriminant(&self.account_id, chain_discriminant)
            .map_err(|_| PaymentQrError::InvalidAccount)?;
        if id.to_i105(chain_discriminant) != self.account_id {
            return Err(PaymentQrError::InvalidAccount);
        }
        let text = self.fields.canonical_json()?;
        let mut frame = Vec::with_capacity(FIELDS_START + text.len() + CRC_LEN);
        frame.extend_from_slice(TAG);
        frame.extend_from_slice(self.network_id.as_bytes());
        frame.extend_from_slice(id.as_bytes());
        frame.extend_from_slice(text.as_bytes());
        frame.extend_from_slice(&hardware_crc64(&frame).to_le_bytes());
        Ok(pack(&frame))
    }

    /// Render a validated payment request as a single numeric segment at level M.
    ///
    /// # Errors
    /// Returns the encoding or QR rendering refusal.
    pub fn render(&self, chain_discriminant: u16) -> Result<QrCode, PaymentQrError> {
        // ZXing fails to detect the v9-M Unicode fixture at common display sizes.
        // Starting at v10 also gives all payment symbols the same count field width.
        let digits = self.encode(chain_discriminant)?;
        QrCode::encode(digits.as_bytes(), EcLevel::M, Segment::Numeric, 10)
            .map_err(PaymentQrError::Render)
    }

    /// Decode scanner text using the wallet's trusted network and display prefix.
    ///
    /// # Errors
    /// Rejects noncanonical digits, malformed frames, foreign networks and invalid details.
    pub fn decode(
        digits: &str,
        expected_network: NetworkId,
        chain_discriminant: u16,
    ) -> Result<Self, PaymentQrError> {
        let frame = unpack(digits)?;
        let (message, crc) = frame.split_at(frame.len() - CRC_LEN);
        if !message.starts_with(TAG) || hardware_crc64(message).to_le_bytes() != crc {
            return Err(PaymentQrError::InvalidFrame);
        }
        if &message[TAG.len()..ACCOUNT_START] != expected_network.as_bytes() {
            return Err(PaymentQrError::WrongNetwork);
        }
        let account = AccountIdBytes::parse(&message[ACCOUNT_START..FIELDS_START])
            .map_err(|_| PaymentQrError::InvalidAccount)?;
        let json_bytes = &message[FIELDS_START..];
        let fields: PaymentFields =
            json::from_slice(json_bytes).map_err(|_| PaymentQrError::InvalidFields)?;
        if fields.canonical_json()?.as_bytes() != json_bytes {
            return Err(PaymentQrError::InvalidFields);
        }
        Ok(Self {
            network_id: expected_network,
            account_id: account.to_i105(chain_discriminant),
            fields,
        })
    }
}

fn pack(frame: &[u8]) -> String {
    let mut text = String::with_capacity((frame.len() * 5).div_ceil(2));
    let mut chunks = frame.chunks_exact(2);
    for pair in &mut chunks {
        write!(text, "{:05}", u16::from_be_bytes([pair[0], pair[1]])).expect("writing to String");
    }
    if let [last] = chunks.remainder() {
        write!(text, "{last:03}").expect("writing to String");
    }
    text
}

fn unpack(digits: &str) -> Result<Vec<u8>, PaymentQrError> {
    let invalid = PaymentQrError::InvalidFrame;
    if digits.len() > MAX_BYTES * 5 / 2 || !digits.as_bytes().iter().all(u8::is_ascii_digit) {
        return Err(invalid);
    }
    let mut frame = Vec::with_capacity(digits.len() * 2 / 5);
    for group in digits.as_bytes().chunks(5) {
        let n = group
            .iter()
            .fold(0u32, |acc, d| acc * 10 + u32::from(d - b'0'));
        match group.len() {
            5 => frame.extend_from_slice(&u16::try_from(n).map_err(|_| invalid)?.to_be_bytes()),
            3 => frame.push(u8::try_from(n).map_err(|_| invalid)?),
            _ => return Err(invalid),
        }
    }
    if frame.len() <= FIELDS_START + CRC_LEN {
        return Err(invalid);
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vectors() -> json::Value {
        json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sdk/payment_qr_v1.json"
        )))
        .unwrap()
    }

    #[test]
    fn payment_qr_shared_vectors_are_exact() {
        let fixture = vectors();
        let network = fixture["networkId"].as_str().unwrap().parse().unwrap();
        let prefix = u16::try_from(fixture["chainDiscriminant"].as_u64().unwrap()).unwrap();
        let recipient = fixture["accountId"].as_str().unwrap();
        let good = fixture["valid"].as_array().unwrap();
        assert!(!good.is_empty());
        for case in good {
            let digits = case["digits"].as_str().unwrap();
            let request = PaymentQrV1 {
                network_id: network,
                account_id: recipient.to_owned(),
                fields: json::from_value(case["fields"].clone()).unwrap(),
            };
            assert_eq!(
                request.encode(prefix).unwrap(),
                digits,
                "{:?}",
                case["name"]
            );
            assert_eq!(
                PaymentQrV1::decode(digits, network, prefix).unwrap(),
                request
            );
            assert_eq!(
                request.encode(prefix + 1),
                Err(PaymentQrError::InvalidAccount)
            );
            let qr = request.render(prefix).unwrap();
            assert!((10..=19).contains(&qr.version()));
            assert_eq!(
                json::Value::Array(crate::qr::tests::module_rows(&qr)),
                case["modules"],
                "{:?}",
                case["name"]
            );
        }
        let bad = fixture["invalid"].as_array().unwrap();
        assert!(!bad.is_empty());
        for case in bad {
            let err = PaymentQrV1::decode(case["digits"].as_str().unwrap(), network, prefix)
                .expect_err(case["name"].as_str().unwrap());
            assert!(!err.to_string().is_empty());
            if case["name"].as_str() == Some("network") {
                assert_eq!(err, PaymentQrError::WrongNetwork);
            }
        }
    }

    #[test]
    fn payment_qr_rejects_empty_and_ambiguous_requests_before_encoding() {
        let fixture = vectors();
        let mut request = PaymentQrV1 {
            network_id: fixture["networkId"].as_str().unwrap().parse().unwrap(),
            account_id: fixture["accountId"].as_str().unwrap().to_owned(),
            fields: PaymentFields::default(),
        };
        let prefix = 369;
        assert_eq!(request.encode(prefix), Err(PaymentQrError::InvalidFields));
        request.fields.amount = Some("1".parse().unwrap());
        request.fields.description = Some("invoice".to_owned());
        assert_eq!(request.encode(prefix), Err(PaymentQrError::InvalidFields));
        request.fields.amount = None;
        for invalid in ["", "a\nb", "abc\u{202e}", &"a".repeat(129)] {
            request.fields.description = Some(invalid.to_owned());
            assert_eq!(request.encode(prefix), Err(PaymentQrError::InvalidFields));
        }
    }

    #[test]
    fn payment_digits_cover_zero_and_max_groups_at_both_lengths() {
        for n in [MAX_BYTES - 1, MAX_BYTES] {
            for byte in [0, 255] {
                let frame = vec![byte; n];
                let digits = pack(&frame);
                assert_eq!(digits.len(), (5 * n).div_ceil(2));
                assert_eq!(unpack(&digits).unwrap(), frame);
            }
        }
    }
}
