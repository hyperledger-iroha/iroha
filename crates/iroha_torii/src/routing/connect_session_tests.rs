use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use rand::rand_core::{TryCryptoRng, TryRngCore};
#[derive(Debug)]
struct FailingConnectSessionRng;
#[derive(Debug)]
struct FailingConnectSessionRngError;
impl std::fmt::Display for FailingConnectSessionRngError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("failing Connect session RNG")
    }
}
impl std::error::Error for FailingConnectSessionRngError {}
impl TryRngCore for FailingConnectSessionRng {
    type Error = FailingConnectSessionRngError;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Err(FailingConnectSessionRngError)
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Err(FailingConnectSessionRngError)
    }
    fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> Result<(), Self::Error> {
        Err(FailingConnectSessionRngError)
    }
}
impl TryCryptoRng for FailingConnectSessionRng {}
#[tokio::test]
async fn connect_session_requires_client_sid() {
    let chain_id: std::sync::Arc<iroha_data_model::ChainId> =
        std::sync::Arc::new("testnet".parse().unwrap());
    let req = ConnectSessionRequest {
        sid: None,
        node: None,
    };
    let err = handle_connect_session(chain_id.clone(), NoritoJson(req))
        .await
        .err();
    assert!(err.is_some());
}
#[tokio::test]
async fn connect_session_accepts_valid_sid_b64() {
    let chain_id: std::sync::Arc<iroha_data_model::ChainId> =
        std::sync::Arc::new("testnet".parse().unwrap());
    let sid_bytes = [7u8; 32];
    let sid_str = B64.encode(sid_bytes);
    let req = ConnectSessionRequest {
        sid: Some(sid_str.clone()),
        node: Some(String::new()),
    };
    let resp = handle_connect_session(chain_id.clone(), NoritoJson(req))
        .await
        .unwrap();
    assert_eq!(resp.0.sid, sid_str);
    assert!(
        resp.0.token_app.len() > 0
            && resp.0.token_wallet.len() > 0
            && resp.0.token_management.len() > 0
            && resp.0.token_relay.len() > 0
    );
    assert!(resp.0.wallet_uri.contains(&sid_str));
    assert!(resp.0.app_uri.contains(&sid_str));
    assert!(resp.0.wallet_uri.contains("&relay="));
    assert!(resp.0.app_uri.contains("&relay="));
}
#[tokio::test]
async fn connect_session_rejects_hex_sid() {
    let chain_id: std::sync::Arc<iroha_data_model::ChainId> =
        std::sync::Arc::new("testnet".parse().unwrap());
    let sid_hex = hex::encode([9u8; 32]);
    let req = ConnectSessionRequest {
        sid: Some(sid_hex),
        node: None,
    };
    let err = handle_connect_session(chain_id.clone(), NoritoJson(req))
        .await
        .err();
    assert!(err.is_some());
}
#[tokio::test]
async fn connect_session_reports_token_rng_failure() {
    let chain_id: std::sync::Arc<iroha_data_model::ChainId> =
        std::sync::Arc::new("testnet".parse().unwrap());
    let sid_str = B64.encode([7u8; 32]);
    let req = ConnectSessionRequest {
        sid: Some(sid_str),
        node: Some(String::new()),
    };
    let err =
        match handle_connect_session_with_rng(chain_id, req, &mut FailingConnectSessionRng).await {
            Ok(_) => panic!("Connect session token RNG failure must be reported"),
            Err(err) => err,
        };
    match err {
        crate::Error::Query(iroha_data_model::ValidationFail::InternalError(message)) => {
            assert!(message.contains("Connect session app token"));
            assert!(message.contains("failing Connect session RNG"));
        }
        other => panic!("expected Connect session RNG internal error, got {other:?}"),
    }
}
