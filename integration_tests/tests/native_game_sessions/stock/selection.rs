//! Check the selected runtime before asking a test driver or desktop wallet to sign.
//! Discovery can only stop a run. The wallet and finality checks still authenticate payment.

use super::*;
use iroha_data_model::{NetworkId, execution_proofs::ExecutionProofProfileV1};
use norito::json;

fn advertised(network: NetworkId, body: &[u8]) -> Result<()> {
    let reply: json::Value = json::from_slice(body)?;
    ensure!(
        reply.get("network_id") == Some(&json::to_value(&network)?)
            && reply.get("enabled") == Some(&json::Value::Bool(true))
            && reply.get("native_game_sessions") == Some(&json::Value::Bool(true)),
        "wrong network or disabled native game sessions"
    );
    let expected = compiled_execution_profile_v1(&stock_replay_profile_id_v1())
        .ok_or_else(|| eyre!("missing compiled Stock profile"))?;
    let profiles: Vec<ExecutionProofProfileV1> = json::from_value(
        reply
            .get("profiles")
            .ok_or_else(|| eyre!("missing profiles"))?
            .clone(),
    )?;
    let mut matches = profiles
        .iter()
        .filter(|item| item.profile_id == expected.profile_id);
    ensure!(
        matches.next() == Some(&expected) && matches.next().is_none(),
        "expected one exact Stock replay profile on the active runtime. Check lifecycle activation and the governed Stock migration cutover before opening a session"
    );
    Ok(())
}

pub(super) async fn check(network: &Network) -> Result<()> {
    const LIMIT: usize = 512 * 1024;
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?;
    ensure!(!network.peers().is_empty(), "empty Stock network");
    for (index, peer) in network.peers().iter().enumerate() {
        let url = peer
            .client()
            .client()
            .endpoint()
            .join("v1/games/capabilities")?;
        let mut response = http
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "peer {index} game capabilities returned {}",
            response.status()
        );
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                chunk.len() <= LIMIT - body.len(),
                "oversized game capabilities"
            );
            body.extend_from_slice(&chunk);
        }
        advertised(network.network_id(), &body).map_err(|err| eyre!("peer {index}: {err}"))?;
    }
    Ok(())
}

#[test]
fn requires_exact_active_stock_descriptor_on_the_same_network() -> Result<()> {
    let id =
        |name: &[u8]| NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(name)));
    let network = id(b"test");
    let profile = compiled_execution_profile_v1(&stock_replay_profile_id_v1()).unwrap();
    let reply = |profiles: Vec<ExecutionProofProfileV1>, enabled: bool| {
        json::to_vec(&norito::json!({
            "network_id": network,
            "enabled": enabled,
            "native_game_sessions": true,
            "profiles": profiles
        }))
    };
    let active = reply(vec![profile], true)?;
    advertised(network, &active)?;
    assert!(advertised(id(b"other"), &active).is_err());
    assert!(advertised(network, &reply(vec![profile], false)?).is_err());
    assert!(advertised(network, &reply(vec![], true)?).is_err());
    assert!(advertised(network, &reply(vec![profile, profile], true)?).is_err());
    let mut other = profile;
    other.rules_hash = Hash::new(b"other rules");
    assert!(advertised(network, &reply(vec![other], true)?).is_err());
    Ok(())
}
