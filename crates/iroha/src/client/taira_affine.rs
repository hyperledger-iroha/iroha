//! Account-authenticated public affine RAM-LFE exercise on Taira.

use iroha_crypto::ram_lfe::expected_taira_affine;
use iroha_torii_shared::{
    TAIRA_CHAIN_DISCRIMINANT, TAIRA_CHAIN_ID, ram_lfe::TairaAffineRequest,
    route_catalog::application_api::RAM_LFE_TAIRA_AFFINE_POST,
};

use super::*;

impl Client {
    /// Request one public affine RAM-LFE evaluation on the configured Taira network.
    ///
    /// The node receives the challenge in clear. Use synthetic bytes only. The
    /// client checks the public result against an independent plaintext calculation.
    /// This diagnostic cannot attest to execution or qualify cryptographic security.
    ///
    /// # Errors
    /// Fails on a non-Taira configuration, signing or HTTP failure, or if the
    /// response differs from the requested network, challenge or expected result.
    pub fn post_taira_ram_lfe_affine(&self, challenge: [u8; 32]) -> Result<TairaAffineResponse> {
        if self.chain.as_str() != TAIRA_CHAIN_ID
            || self.account_chain_discriminant != TAIRA_CHAIN_DISCRIMINANT
        {
            return Err(eyre!(
                "RAM-LFE affine evaluation requires a Taira client configuration"
            ));
        }
        let request = TairaAffineRequest {
            network_id: self.network_id,
            challenge: hex::encode(challenge),
        };
        let url = join_torii_url(&self.torii_url, RAM_LFE_TAIRA_AFFINE_POST.path());
        let response = self.send_builder(
            self.account_signed_request(HttpMethod::POST, url, norito::json::to_vec(&request)?)?
                .replace_header("Content-Type", APPLICATION_JSON)
                .replace_header("Accept", APPLICATION_JSON)
                .max_response_bytes(4096),
        )?;
        if response.status() != StatusCode::OK {
            return Err(eyre!(
                "Taira RAM-LFE evaluation returned HTTP {}",
                response.status()
            ));
        }
        if response.headers().get_all("content-type").iter().count() != 1
            || !Self::is_exact_json_content_type(Self::response_content_type(&response))
        {
            return Err(eyre!("Taira RAM-LFE evaluation requires a JSON response"));
        }
        let result: TairaAffineResponse = norito::json::from_slice(response.body())?;
        if result.network_id != request.network_id || result.challenge != request.challenge {
            return Err(eyre!("Taira RAM-LFE network or challenge mismatch"));
        }
        let expected = expected_taira_affine(&challenge);
        if result.production_qualified
            || result.profile_identity != hex::encode(expected.profile_identity)
            || result.output != expected.output
            || result.output_level != expected.output_level
            || result.galois_applications != expected.galois_applications
        {
            return Err(eyre!(
                "Taira RAM-LFE response differs from the public test vector"
            ));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{
        evidence_http_tests::{
            base_url, capture_request, capture_requests, client_with_base_url, json_response,
        },
        tests::assert_canonical_account_signed_json_request,
    };

    const CHALLENGE: [u8; 32] = [0xab; 32];

    fn fixture() -> (Client, TairaAffineResponse) {
        let mut client = client_with_base_url(base_url().join("gateway/").unwrap());
        client.chain = TAIRA_CHAIN_ID.into();
        client.account_chain_discriminant = TAIRA_CHAIN_DISCRIMINANT;
        let expected = expected_taira_affine(&CHALLENGE);
        let response = TairaAffineResponse {
            network_id: client.network_id,
            challenge: hex::encode(CHALLENGE),
            profile_identity: hex::encode(expected.profile_identity),
            output: expected.output.to_vec(),
            output_level: expected.output_level,
            galois_applications: expected.galois_applications,
            production_qualified: false,
        };
        (client, response)
    }

    #[test]
    fn taira_affine_signs_the_exact_network_challenge_and_gateway_path() {
        let (mut client, response) = fixture();
        for name in ["Content-Type", "Accept"] {
            client
                .headers
                .insert(name.to_owned(), APPLICATION_NORITO.to_owned());
        }
        let body = norito::json::to_json(&response).unwrap();
        let (result, sent) = capture_request(json_response(StatusCode::OK, &body), |transport| {
            client
                .clone()
                .with_test_http_transport(transport)
                .post_taira_ram_lfe_affine(CHALLENGE)
        });
        assert_eq!(result.unwrap(), response);
        assert_eq!(sent.method, HttpMethod::POST);
        assert_eq!(sent.timeout, Some(client.torii_request_timeout));
        assert_eq!(sent.max_response_bytes, 4096);
        assert_eq!(sent.url.path(), "/gateway/v1/ram-lfe/taira/affine");
        assert_canonical_account_signed_json_request(&client, &sent);
        for key in ["content-type", "accept"] {
            let values: Vec<_> = sent
                .headers
                .iter()
                .filter(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
                .collect();
            assert_eq!(values, [APPLICATION_JSON]);
        }
        let request: TairaAffineRequest = norito::json::from_slice(&sent.body).unwrap();
        assert_eq!(request.network_id, client.network_id);
        assert_eq!(request.challenge, "ab".repeat(32));
    }

    #[test]
    fn taira_affine_rejects_failed_or_ambiguous_http_responses() {
        let (client, response) = fixture();
        let body = norito::json::to_json(&response).unwrap();
        let mut ambiguous = json_response(StatusCode::OK, &body);
        ambiguous
            .headers_mut()
            .append("content-type", APPLICATION_NORITO.parse().unwrap());
        for response in [
            ambiguous,
            json_response(StatusCode::ACCEPTED, &body),
            json_response(StatusCode::NOT_FOUND, &body),
            json_response(StatusCode::OK, &format!("{body}{}", " ".repeat(4096))),
        ] {
            let (result, _) = capture_request(response, |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .post_taira_ram_lfe_affine(CHALLENGE)
            });
            assert!(result.is_err());
        }
    }

    #[test]
    fn taira_affine_refuses_wrong_chain_or_address_network_before_sending() {
        let (client, _) = fixture();
        let mut wrong_chain = client.clone();
        wrong_chain.chain = "another-network".into();
        let mut wrong_discriminant = client;
        wrong_discriminant.account_chain_discriminant =
            iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT;
        for client in [wrong_chain, wrong_discriminant] {
            let (result, sent) =
                capture_requests(json_response(StatusCode::OK, "{}"), |transport| {
                    client
                        .with_test_http_transport(transport)
                        .post_taira_ram_lfe_affine(CHALLENGE)
                });
            assert!(result.is_err());
            assert!(sent.is_empty());
        }
    }

    #[test]
    fn taira_affine_rejects_substitution_and_production_claims() {
        let (client, expected) = fixture();
        let mutations: &[fn(&mut TairaAffineResponse)] = &[
            |r| {
                r.network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                    Hash::new(b"other genesis"),
                ))
            },
            |r| r.challenge.make_ascii_uppercase(),
            |r| r.profile_identity.clear(),
            |r| r.output[5] ^= 1,
            |r| r.output.truncate(31),
            |r| r.output_level += 1,
            |r| r.galois_applications += 1,
            |r| r.production_qualified = true,
        ];
        for mutate in mutations {
            let mut response = expected.clone();
            mutate(&mut response);
            let body = norito::json::to_json(&response).unwrap();
            let (result, _) = capture_request(json_response(StatusCode::OK, &body), |transport| {
                client
                    .clone()
                    .with_test_http_transport(transport)
                    .post_taira_ram_lfe_affine(CHALLENGE)
            });
            assert!(result.is_err(), "accepted {response:?}");
        }
    }
}
