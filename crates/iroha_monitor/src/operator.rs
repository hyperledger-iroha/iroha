//! Optional operator identity for the two read-only Sumeragi requests.
//! The identity stays in the polling client and never enters the UI or logs.
use eyre::{Result, WrapErr, eyre};
use iroha::{
    client::{
        Client, canonical_request_signature_header_value, canonical_request_timestamp_header_value,
    },
    crypto::{ExposedPrivateKey, KeyPair, MAX_PRIVATE_KEY_FILE_BYTES, PrivateKey, Signature},
};
use iroha_data_model::NetworkId;
use rand::rand_core::TryRng as _;
use reqwest::{
    Method, Url,
    header::{HeaderMap, HeaderValue},
};
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub(crate) struct Operator {
    pub(crate) client: crate::fetch::PollingClient,
    network: NetworkId,
    key: KeyPair,
}

impl Operator {
    pub(crate) fn load(network: NetworkId, path: &Path) -> Result<Self> {
        let bytes = iroha_fs::read_private(path, MAX_PRIVATE_KEY_FILE_BYTES)
            .wrap_err("cannot read the private operator key file")?;
        Self::parse(network, &bytes)
    }

    fn parse(network: NetworkId, bytes: &[u8]) -> Result<Self> {
        let invalid = || eyre!("expected one canonical operator private key");
        let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        if text.is_empty() || !text.is_ascii() || text.contains(['\r', '\n']) {
            return Err(invalid());
        }
        let private: PrivateKey = text.parse().map_err(|_| invalid())?;
        let canonical = Zeroizing::new(
            ExposedPrivateKey(private.clone())
                .try_to_multihash_string()
                .map_err(|_| invalid())?,
        );
        if canonical.as_str() != text {
            return Err(invalid());
        }
        Ok(Self {
            client: crate::fetch::PollingClient::for_operator()?,
            network,
            key: KeyPair::from_private_key(private).map_err(|_| invalid())?,
        })
    }

    pub(crate) fn headers(&self, url: &Url) -> Result<HeaderMap> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)?
            .as_millis()
            .try_into()?;
        let mut bytes = [0; 16];
        rand::rngs::SysRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| eyre!("operator nonce generation failed"))?;
        let nonce = format!("{:032x}", u128::from_be_bytes(bytes));
        let message = Client::operator_network_request_message(
            &self.network,
            &Method::GET,
            url,
            &[],
            timestamp,
            &nonce,
        )?;
        let signature = Signature::try_new(self.key.private_key(), &message)
            .map_err(|_| eyre!("operator signing failed"))?;
        let mut headers = HeaderMap::new();
        for (name, value) in [
            (
                "x-iroha-operator-public-key",
                self.key
                    .public_key()
                    .try_to_multihash_string()
                    .map_err(|_| eyre!("invalid operator public key"))?,
            ),
            (
                "x-iroha-operator-timestamp-ms",
                canonical_request_timestamp_header_value(timestamp)?,
            ),
            ("x-iroha-operator-nonce", nonce),
            (
                "x-iroha-operator-signature",
                canonical_request_signature_header_value(&signature)?,
            ),
        ] {
            let mut value = HeaderValue::from_str(&value)?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        Ok(headers)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use iroha::crypto::{Algorithm, Hash, HashOf};

    pub(crate) fn fixture() -> Operator {
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"test chain")));
        let key = KeyPair::from_seed(vec![8; 32], Algorithm::Ed25519);
        Operator {
            client: crate::fetch::PollingClient::for_operator().unwrap(),
            network,
            key,
        }
    }

    #[test]
    fn reads_only_canonical_keys_and_redacts_parse_errors() {
        let op = fixture();
        let text = Zeroizing::new(
            ExposedPrivateKey(op.key.private_key().clone())
                .try_to_multihash_string()
                .unwrap(),
        );
        let loaded = Operator::parse(op.network, text.as_bytes()).unwrap();
        assert_eq!(loaded.key.public_key(), op.key.public_key());
        for invalid in ["", "bogus", "two\nlines", "bad\r\n"] {
            assert_eq!(
                Operator::parse(op.network, invalid.as_bytes())
                    .err()
                    .unwrap()
                    .to_string(),
                "expected one canonical operator private key"
            );
        }
        assert!(Operator::load(op.network, Path::new("nonexistent-test-key")).is_err());
    }

    #[test]
    fn signs_each_get_with_a_fresh_nonce_using_the_sdk_message() {
        let op = fixture();
        let url = Url::parse("https://example.invalid/v1/sumeragi/status").unwrap();
        let headers = op.headers(&url).unwrap();
        let nonce = headers["x-iroha-operator-nonce"].to_str().unwrap();
        assert_ne!(
            nonce,
            op.headers(&url).unwrap()["x-iroha-operator-nonce"]
                .to_str()
                .unwrap()
        );
        let timestamp = headers["x-iroha-operator-timestamp-ms"]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let canonical = Client::operator_network_request_message(
            &op.network,
            &Method::GET,
            &url,
            &[],
            timestamp,
            nonce,
        )
        .unwrap();
        let signature = Signature::try_new(op.key.private_key(), &canonical).unwrap();
        assert_eq!(
            headers["x-iroha-operator-signature"].to_str().unwrap(),
            canonical_request_signature_header_value(&signature).unwrap()
        );
        assert_eq!(
            headers["x-iroha-operator-public-key"].to_str().unwrap(),
            op.key.public_key().try_to_multihash_string().unwrap()
        );
        assert!(headers.values().all(HeaderValue::is_sensitive));
    }
}
