//! Connect payload of the client application.
//!
//! Only the isolated network worker parses it. The other processes pass the bytes on unread.

use iroha_crypto::soranet::certificate::validate_tls_server_name;
use iroha_data_model::soranet::vpn::{
    VPN_DEFAULT_TUNNEL_MTU_BYTES, VPN_HELPER_TICKET_LEN, VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1,
};
use norito::json::{self, Map as JsonMap, Value as JsonValue};
use sora_vpn_helper::{quic::RelayPins, routes::Network};
use zeroize::{Zeroize as _, Zeroizing};

use crate::controller::{
    error::{ControllerError, invalid},
    hex_text::{parse_hex, parse_session_id},
    policy::SessionPolicy,
    relay_address::RelayAddress,
};

const TICKET_KEY: &str = "helperTicketHex";
const METERING_SEED_KEY: &str = "meteringPrivateKeySeedHex";
const FIELDS: [&str; 17] = [
    "sessionId",
    "relayEndpoint",
    TICKET_KEY,
    "relayIdHex",
    "relayMlDsa65PublicKeyHex",
    "descriptorCommitHex",
    "tlsServerName",
    "relayTlsSpkiSha256Hex",
    "relayCertificateSha256Hex",
    "directorySnapshotDigestHex",
    "paddingBudgetMs",
    "routePushes",
    "excludedRoutes",
    "dnsServers",
    "tunnelAddresses",
    "mtuBytes",
    METERING_SEED_KEY,
];

/// What a client application asks for. Nothing in it is authenticated yet.
pub(crate) struct ConnectRequest {
    pub(crate) policy: SessionPolicy,
    pub(crate) relay: RelayAddress,
    /// Seed of the key that signs the usage vouchers.
    pub(crate) metering_seed: Zeroizing<[u8; 32]>,
}

impl ConnectRequest {
    pub(crate) fn parse(payload: &[u8]) -> Result<Self, ControllerError> {
        let Ok(text) = std::str::from_utf8(payload) else {
            return invalid("the payload is not UTF-8 text");
        };
        let fields = Fields::parse(text)?;
        let session_id = parse_session_id(fields.text("sessionId")?)?;
        let endpoint = fields.text("relayEndpoint")?.to_owned();
        let relay = RelayAddress::parse(&endpoint)?;
        let tls_server_name = fields.text("tlsServerName")?.to_owned();
        if let Err(error) = validate_tls_server_name(&tls_server_name) {
            return invalid(format!("tlsServerName is invalid: {error}"));
        }
        let padding_budget_ms = match u16::try_from(fields.number("paddingBudgetMs")?) {
            Ok(milliseconds) if milliseconds > 0 => milliseconds,
            _ => return invalid("paddingBudgetMs must be a positive 16-bit number"),
        };
        let mldsa65_public_key: [u8; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1] =
            fields.hex("relayMlDsa65PublicKeyHex")?;
        let ticket_frame: Zeroizing<[u8; VPN_HELPER_TICKET_LEN]> =
            Zeroizing::new(fields.hex(TICKET_KEY)?);
        let policy = SessionPolicy {
            session_id,
            pins: RelayPins {
                endpoint,
                relay_id: fields.hex("relayIdHex")?,
                mldsa65_public_key: mldsa65_public_key.to_vec(),
                descriptor_commit: fields.hex("descriptorCommitHex")?,
                tls_spki_sha256: fields.hex("relayTlsSpkiSha256Hex")?,
                certificate_sha256: fields.hex("relayCertificateSha256Hex")?,
                directory_snapshot_digest: fields.hex("directorySnapshotDigestHex")?,
                tls_server_name,
            },
            padding_budget_ms,
            pushed_routes: fields.networks("routePushes")?,
            excluded_routes: fields.networks("excludedRoutes")?,
            dns_servers: fields.list("dnsServers")?,
            ticket_frame: Zeroizing::new(ticket_frame.to_vec()),
        };
        policy.check()?;
        if fields.texts("tunnelAddresses")? != policy.tunnel_addresses() {
            return invalid("tunnelAddresses are not the addresses of this session");
        }
        if fields.number("mtuBytes")? != u64::from(VPN_DEFAULT_TUNNEL_MTU_BYTES) {
            return invalid(format!("mtuBytes must be {VPN_DEFAULT_TUNNEL_MTU_BYTES}"));
        }
        Ok(Self {
            policy,
            relay,
            metering_seed: Zeroizing::new(fields.hex(METERING_SEED_KEY)?),
        })
    }
}

/// Fields of the payload. The secret ones are wiped at the end.
struct Fields(JsonMap);

impl Drop for Fields {
    fn drop(&mut self) {
        for key in [TICKET_KEY, METERING_SEED_KEY] {
            if let Some(JsonValue::String(secret)) = self.0.get_mut(key) {
                secret.zeroize();
            }
        }
    }
}

impl Fields {
    fn parse(text: &str) -> Result<Self, ControllerError> {
        let value: JsonValue = json::from_str(text)
            .map_err(|error| ControllerError::InvalidPayload(error.to_string()))?;
        let JsonValue::Object(fields) = value else {
            return invalid("the payload must be a JSON object");
        };
        let fields = Self(fields);
        // A misspelled or retired field must not be ignored silently.
        if let Some(key) = fields.0.keys().find(|key| !FIELDS.contains(&key.as_str())) {
            return invalid(format!("unknown field {key:?}"));
        }
        Ok(fields)
    }

    fn text(&self, key: &str) -> Result<&str, ControllerError> {
        match self.0.get(key).and_then(JsonValue::as_str) {
            Some(text) => Ok(text),
            None => invalid(format!("{key} must be a string")),
        }
    }

    fn number(&self, key: &str) -> Result<u64, ControllerError> {
        match self.0.get(key).and_then(JsonValue::as_u64) {
            Some(number) => Ok(number),
            None => invalid(format!("{key} must be an unsigned integer")),
        }
    }

    fn texts(&self, key: &str) -> Result<Vec<&str>, ControllerError> {
        let texts = self
            .0
            .get(key)
            .and_then(JsonValue::as_array)
            .and_then(|values| values.iter().map(JsonValue::as_str).collect());
        match texts {
            Some(texts) => Ok(texts),
            None => invalid(format!("{key} must be an array of strings")),
        }
    }

    fn hex<const N: usize>(&self, key: &str) -> Result<[u8; N], ControllerError> {
        parse_hex(self.text(key)?, key)
    }

    /// Values in their canonical text form, which the ticket covers.
    fn list<T: std::str::FromStr + ToString>(&self, key: &str) -> Result<Vec<T>, ControllerError> {
        self.texts(key)?
            .into_iter()
            .map(|text| match text.parse::<T>() {
                Ok(value) if value.to_string() == text => Ok(value),
                _ => invalid(format!("{key} has the invalid or unusual entry {text:?}")),
            })
            .collect()
    }

    fn networks(&self, key: &str) -> Result<Vec<Network>, ControllerError> {
        let networks: Vec<Network> = self.list(key)?;
        if (1..networks.len()).any(|index| networks[..index].contains(&networks[index])) {
            return invalid(format!("{key} has the same network twice"));
        }
        Ok(networks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::test_policy::{METERING_SEED, NOW_MS, issuer, payload, policy};

    #[test]
    fn a_payload_carries_the_signed_policy_and_the_payer_key() {
        let signed = policy();
        let request = ConnectRequest::parse(payload(&signed).as_bytes()).expect("payload");
        assert_eq!(request.policy, signed);
        assert_eq!(*request.metering_seed, METERING_SEED);
        assert_eq!(
            request.relay,
            RelayAddress::parse(&signed.pins.endpoint).expect("endpoint")
        );
        request
            .policy
            .authenticate(&issuer(), NOW_MS)
            .expect("signed policy");
    }

    #[test]
    fn every_field_is_required_and_no_other_one_is_accepted() {
        let valid = payload(&policy());
        for field in FIELDS {
            let missing = valid.replacen(&format!("\"{field}\":"), "\"retired\":", 1);
            assert_ne!(missing, valid, "{field}");
            assert!(
                ConnectRequest::parse(missing.as_bytes()).is_err(),
                "{field}"
            );
            let null = {
                let mut fields = Fields::parse(&valid).expect("payload");
                fields.0.insert(field.to_owned(), JsonValue::Null);
                json::to_string(&JsonValue::Object(std::mem::take(&mut fields.0))).expect("text")
            };
            assert!(ConnectRequest::parse(null.as_bytes()).is_err(), "{field}");
        }
        for extra in [
            r#","exitClass":"standard"}"#,
            r#","leaseSecs":600}"#,
            r#","helper_ticket_hex":"00"}"#,
        ] {
            let changed = format!("{}{extra}", valid.trim_end_matches('}'));
            assert!(matches!(
                ConnectRequest::parse(changed.as_bytes()),
                Err(ControllerError::InvalidPayload(reason)) if reason.contains("unknown field")
            ));
        }
        for other in [&b"[]"[..], b"", b"{", b"\xff"] {
            assert!(ConnectRequest::parse(other).is_err());
        }
    }

    #[test]
    fn unusual_values_are_refused() {
        let valid = payload(&policy());
        for (from, to) in [
            ("\"0.0.0.0/0\"", "\"0.0.0.0/33\""),
            ("\"0.0.0.0/0\"", "\"0.0.0.0/00\""),
            ("\"0.0.0.0/0\"", "\"2001:DB8::/32\""),
            ("\"0.0.0.0/0\"", "\"10.0.0.1/8\""),
            ("\"0.0.0.0/0\"", "\"10.0.0.0/8\",\"10.0.0.0/8\""),
            ("\"0.0.0.0/0\"", ""),
            ("\"1.1.1.1\"", "\"1.1.1.1 \""),
            ("\"1.1.1.1\"", "\"0.0.0.0\""),
            ("\"1.1.1.1\"", "1"),
            ("\"1.1.1.1\"", ""),
            ("\"paddingBudgetMs\":15", "\"paddingBudgetMs\":0"),
            ("\"paddingBudgetMs\":15", "\"paddingBudgetMs\":65536"),
            ("\"paddingBudgetMs\":15", "\"paddingBudgetMs\":\"15\""),
            ("\"mtuBytes\":1280", "\"mtuBytes\":1500"),
            ("relay.example", "relay_example"),
            ("/udp/7777/quic", "/tcp/7777/quic"),
            ("/30\"", "/29\""),
            ("6666", "666"),
            ("cdcd", "CDCD"),
        ] {
            let changed = valid.replacen(from, to, 1);
            assert_ne!(changed, valid, "{from}");
            assert!(
                ConnectRequest::parse(changed.as_bytes()).is_err(),
                "{from} -> {to}"
            );
        }
    }
}
