//! Account-signed, public-data RAM-LFE evaluation on Taira.

use iroha_data_model::NetworkId;
use norito::derive::{JsonDeserialize, JsonSerialize};

/// Input to `POST /v1/ram-lfe/taira/affine`. The node sees the challenge in clear.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct TairaAffineRequest {
    /// Exact genesis identity bound by the account signature.
    pub network_id: NetworkId,
    /// Public test vector of 32 bytes, in lowercase hex. Never send secrets.
    pub challenge: String,
}

/// Public check of a single evaluation. This has no receipt or proof semantics.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct TairaAffineResponse {
    /// Serving network's genesis identity.
    pub network_id: NetworkId,
    /// Echo of the public challenge.
    pub challenge: String,
    /// Exact RNS-BGV parameter identity in lowercase hex.
    pub profile_identity: String,
    /// The 32 opened affine outputs in emission order, each in 0..=256.
    pub output: Vec<u16>,
    /// Ciphertext level at opening.
    pub output_level: usize,
    /// Number of Galois applications performed during evaluation.
    pub galois_applications: usize,
    /// Always false. A successful exercise cannot qualify a profile.
    pub production_qualified: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taira_affine_wire_contract_is_closed() {
        let request = TairaAffineRequest {
            network_id: NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"Taira affine wire test"),
            )),
            challenge: "ff".repeat(32),
        };
        let body = norito::json::to_json(&request).unwrap();
        assert_eq!(
            norito::json::from_str::<TairaAffineRequest>(&body).unwrap(),
            request
        );
        let extra = body.replacen('{', r#"{"secret":"rejected","#, 1);
        assert!(norito::json::from_str::<TairaAffineRequest>(&extra).is_err());
        let response = TairaAffineResponse {
            network_id: request.network_id,
            challenge: request.challenge,
            profile_identity: "ef".repeat(32),
            output: vec![256; 32],
            output_level: 0,
            galois_applications: 22,
            production_qualified: false,
        };
        let body = norito::json::to_vec(&response).unwrap();
        assert_eq!(
            norito::json::from_slice::<TairaAffineResponse>(&body).unwrap(),
            response
        );
        assert!(norito::json::from_slice::<TairaAffineRequest>(&body).is_err());
    }
}
