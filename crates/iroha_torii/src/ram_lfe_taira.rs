//! Account-authenticated, public-data RAM-LFE evaluation on Taira.
//! This module has no registry, resolver secret, signing key or ledger write path.

use std::net::SocketAddr;

use axum::{
    Extension,
    extract::{ConnectInfo, State},
    http::HeaderMap,
};
use iroha_crypto::ram_lfe::evaluate_taira_affine;
use iroha_data_model::{NetworkId, account::address::chain_discriminant};
use iroha_torii_shared::{
    TAIRA_CHAIN_DISCRIMINANT, TAIRA_CHAIN_ID,
    ram_lfe::{TairaAffineRequest, TairaAffineResponse},
    route_catalog::application_api::RAM_LFE_TAIRA_AFFINE_POST,
};
use tokio::sync::Semaphore;

use crate::{
    AxResponse, Error, SharedAppState, acquire_query_admission, app_auth::VerifiedCanonicalRequest,
    check_access, json_ok, panic_recovery, utils::extractors::JsonOnly,
};

/// The two required fields fit in 180 bytes. Bound the signed body before decoding.
pub(super) const MAX_BODY_BYTES: usize = 256;

// All listeners share this budget. No queue of pending key generations.
static EVALUATION: Semaphore = Semaphore::const_new(1);

fn admit_challenge(
    chain: &str,
    discriminant: u16,
    network: NetworkId,
    request: &TairaAffineRequest,
) -> Result<[u8; 32], Error> {
    if chain != TAIRA_CHAIN_ID || discriminant != TAIRA_CHAIN_DISCRIMINANT {
        return Err(Error::AppForbidden {
            code: "ram_lfe_taira_only",
            message: "The public RAM-LFE exercise is available only on Taira.".into(),
        });
    }
    if request.network_id != network {
        return Err(Error::AppConflict {
            code: "ram_lfe_network_mismatch",
            message: "The challenge targets a different genesis.".into(),
        });
    }
    let mut challenge = [0; 32];
    if request.challenge.bytes().any(|b| b.is_ascii_uppercase())
        || hex::decode_to_slice(&request.challenge, &mut challenge).is_err()
    {
        return Err(Error::AppQueryValidation {
            code: "ram_lfe_invalid_challenge",
            message: "Supply exactly 32 public bytes as 64 lowercase hexadecimal digits.".into(),
        });
    }
    Ok(challenge)
}

pub(super) async fn handler_ram_lfe_taira_affine(
    State(app): State<SharedAppState>,
    Extension(_): Extension<VerifiedCanonicalRequest>,
    headers: HeaderMap,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    JsonOnly(request): JsonOnly<TairaAffineRequest>,
) -> Result<AxResponse, Error> {
    let endpoint = RAM_LFE_TAIRA_AFFINE_POST.path();
    check_access(&app, &headers, Some(remote.ip()), endpoint).await?;
    let network_id = *app.state.network_id_ref();
    let challenge = admit_challenge(
        app.state.chain_id_ref().as_str(),
        chain_discriminant(),
        network_id,
        &request,
    )?;
    let permit = EVALUATION
        .try_acquire()
        .map_err(|_| Error::ProofRateLimited {
            endpoint,
            retry_after_secs: app.proof_limits.retry_after.as_secs().max(1),
        })?;
    let admission = acquire_query_admission(&app, true).await?;
    let task = panic_recovery::spawn_blocking_recoverable(move || {
        // Client disconnects must not free capacity while CPU and memory are in use.
        let _leases = (permit, admission);
        evaluate_taira_affine(&challenge)
    });
    let unavailable = || Error::AppServiceUnavailable {
        code: "ram_lfe_evaluation_failed",
        message: "The node could not complete and check the encrypted evaluation.".into(),
    };
    let result = panic_recovery::join_recoverable(task)
        .await
        .map_err(|error| {
            iroha_logger::error!(%error, "Taira affine worker failed");
            unavailable()
        })?
        .map_err(|error| {
            iroha_logger::error!(%error, "Taira affine evaluation failed");
            unavailable()
        })?;
    json_ok(&TairaAffineResponse {
        network_id,
        challenge: request.challenge,
        profile_identity: hex::encode(result.profile_identity),
        output: result.output.to_vec(),
        output_level: result.output_level,
        galois_applications: result.galois_applications,
        production_qualified: false,
    })
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{Hash, HashOf};

    use super::*;

    #[test]
    fn taira_affine_binds_deployment_and_rejects_noncanonical_challenges() {
        let network =
            |seed| NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([seed])));
        let mut request = TairaAffineRequest {
            network_id: network(1),
            challenge: "ab".repeat(32),
        };
        let admit = |request: &TairaAffineRequest| {
            admit_challenge(
                TAIRA_CHAIN_ID,
                TAIRA_CHAIN_DISCRIMINANT,
                network(1),
                request,
            )
        };
        assert_eq!(admit(&request).unwrap(), [0xab; 32]);
        for (chain, prefix) in [("other", TAIRA_CHAIN_DISCRIMINANT), (TAIRA_CHAIN_ID, 753)] {
            assert!(matches!(
                admit_challenge(chain, prefix, network(1), &request),
                Err(Error::AppForbidden { .. })
            ));
        }
        request.network_id = network(2);
        assert!(matches!(admit(&request), Err(Error::AppConflict { .. })));
        request.network_id = network(1);
        for invalid in [
            "",
            "aa",
            &"a".repeat(65),
            &"FF".repeat(32),
            &"zz".repeat(32),
        ] {
            request.challenge = invalid.to_owned();
            assert!(matches!(
                admit(&request),
                Err(Error::AppQueryValidation { .. })
            ));
        }
    }
}
