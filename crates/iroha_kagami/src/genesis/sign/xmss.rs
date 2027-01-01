//! Join the public enrollment rows by validator, never by arrival order.
use iroha_crypto::Algorithm;
use iroha_data_model::{
    block::{SignedBlock, consensus::SumeragiRootScope},
    parameter::CustomParameter,
    sumeragi_finality::{authenticated_genesis, xmss_parameter_v1},
};
use iroha_model_base::peer::PeerId;
use std::collections::BTreeMap;

pub(super) struct Registration {
    validators: Vec<PeerId>,
    keys: Vec<[u8; 40]>,
}

impl Registration {
    pub(super) fn parse(raw: &str, mut validators: Vec<PeerId>) -> Result<Self, &'static str> {
        if raw.len() > 128 * 1024 || validators.len() != 4 {
            return Err("expected four Taira enrollment rows");
        }
        let rows: Vec<BTreeMap<String, String>> =
            norito::json::from_str(raw).map_err(|_| "invalid public XMSS roster JSON")?;
        if rows.len() != validators.len()
            || norito::json::to_json(&rows).map_err(|_| "invalid enrollment row")? != raw
        {
            return Err("use one compact canonical JSON array of validator and xmss_key_hex rows");
        }
        let mut supplied = BTreeMap::new();
        for mut row in rows {
            let validator = row.remove("validator").ok_or("missing validator")?;
            let text = row.remove("xmss_key_hex").ok_or("missing xmss_key_hex")?;
            let mut key = [0; 40];
            if !row.is_empty()
                || hex::decode_to_slice(&text, &mut key).is_err()
                || hex::encode(key) != text
                || supplied.insert(validator, key).is_some()
            {
                return Err("invalid or repeated XMSS seat");
            }
        }
        // genesis_registrations returns a BTreeMap keyed by the native PeerId.
        validators.sort();
        let mut keys = Vec::with_capacity(validators.len());
        for peer in &validators {
            if !matches!(peer.public_key().try_algorithm(), Ok(Algorithm::MlDsa)) {
                return Err("XMSS seats require ML-DSA-65 validators");
            }
            let name = peer
                .public_key()
                .try_to_multihash_string()
                .map_err(|_| "invalid validator key")?;
            keys.push(
                supplied
                    .remove(&name)
                    .ok_or("roster does not match the native committee")?,
            );
        }
        xmss_parameter_v1(&keys)?;
        Ok(Self { validators, keys })
    }

    pub(super) fn parameter(&self) -> Result<CustomParameter, &'static str> {
        xmss_parameter_v1(&self.keys)
    }

    // Authenticate the final signed bytes before publishing any artifact or identity marker.
    pub(super) fn verify(&self, block: &SignedBlock) -> Result<(), &'static str> {
        let auth = authenticated_genesis(block)
            .map_err(|_| "could not authenticate signed XMSS genesis")?;
        let roster = auth
            .xmss_roster()
            .ok_or("missing signed XMSS registration")?
            .clone();
        let (epoch, scope) = auth.into_parts();
        if scope != SumeragiRootScope::Global
            || !epoch
                .committee
                .iter()
                .map(|m| &m.validator)
                .eq(self.validators.iter())
            || roster.for_epoch(&epoch) != Some(self.keys.as_slice())
        {
            return Err("signed XMSS assignments differ from enrolled seats");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;

    #[test]
    fn rows_follow_peer_order_and_reject_ambiguous_credentials() {
        let mut peers = (1..=4)
            .map(|b| {
                let pair = KeyPair::try_from_seed(vec![b; 32], Algorithm::MlDsa).unwrap();
                PeerId::new(pair.public_key().clone())
            })
            .collect::<Vec<_>>();
        peers.sort();
        let mut rows = peers
            .iter()
            .enumerate()
            .map(|(seat, p)| {
                BTreeMap::from([
                    (
                        "validator",
                        p.public_key().try_to_multihash_string().unwrap(),
                    ),
                    ("xmss_key_hex", hex::encode([seat as u8 + 1; 40])),
                ])
            })
            .collect::<Vec<_>>();
        rows.reverse();
        let raw = norito::json::to_json(&rows).unwrap();
        let registration = Registration::parse(&raw, peers.clone()).unwrap();
        assert_eq!(registration.keys, [[1; 40], [2; 40], [3; 40], [4; 40]]);
        for field in ["validator", "xmss_key_hex"] {
            let mut bad = rows.clone();
            bad[0].insert(field, rows[1][field].clone());
            assert!(
                Registration::parse(&norito::json::to_json(&bad).unwrap(), peers.clone()).is_err()
            );
        }
        for (field, value) in [
            ("validator", "other"),
            ("xmss_key_hex", "00"),
            ("extra", "bad"),
        ] {
            let mut bad = rows.clone();
            bad[0].insert(field, value.to_owned());
            assert!(
                Registration::parse(&norito::json::to_json(&bad).unwrap(), peers.clone()).is_err()
            );
        }
        rows.pop();
        assert!(Registration::parse(&norito::json::to_json(&rows).unwrap(), peers).is_err());
    }
}
