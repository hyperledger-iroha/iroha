//! Exercise the case's actual SDK read with scripted Torii responses.

use super::*;
use iroha::http::{HttpTransport, Method, Response, TransportFuture, TransportRequest};
use iroha_torii_shared::{ErrorDetails, ErrorEnvelope};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Debug)]
struct CommitteeTransport {
    responses: Mutex<VecDeque<Response<Vec<u8>>>>,
    timeouts: Mutex<Vec<Duration>>,
}

impl HttpTransport for CommitteeTransport {
    fn send_blocking(&self, _: TransportRequest) -> Result<Response<Vec<u8>>> {
        panic!("the SDK committee GET uses asynchronous dispatch")
    }

    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            assert_eq!(request.method, Method::GET);
            assert_eq!(request.url.path(), "/v1/sccp/committees/2");
            assert!(request.url.query().is_none() && request.body.is_empty());
            self.timeouts.lock().unwrap().push(request.timeout.unwrap());
            Ok(self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected extra request"))
        })
    }
}

fn client_for(responses: Vec<Response<Vec<u8>>>) -> Result<(Client, Arc<CommitteeTransport>)> {
    let config = iroha::config::Config {
        chain: "sccp-committee-read-control".into(),
        network_id: NetworkId::from_genesis_hash(iroha::crypto::HashOf::from_untyped_unchecked(
            Hash::new(b"sccp-committee-read-control"),
        )),
        key_pair: iroha_test_samples::ALICE_KEYPAIR.clone(),
        account: ALICE_ID.clone(),
        account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
        http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
        torii_api_url: "http://committee.invalid/".parse()?,
        torii_request_timeout: Duration::from_secs(10),
        basic_auth: None,
        api_token: None,
        transaction_add_nonce: false,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(10),
        sorafs_alias_cache: iroha::config::AliasCache::default().into_policy(),
        sorafs_anonymity_policy: Default::default(),
        sorafs_rollout_phase: Default::default(),
    };
    let transport = Arc::new(CommitteeTransport {
        responses: Mutex::new(responses.into()),
        timeouts: Mutex::default(),
    });
    Ok((
        Client::with_http_transport(config, transport.clone())?,
        transport,
    ))
}

fn refusal(status: u16, code: &str, message: &str) -> Result<Response<Vec<u8>>> {
    let envelope = ErrorEnvelope::new(code, message).with_details(ErrorDetails {
        retry_after_seconds: Some(1),
        ..Default::default()
    });
    Ok(Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .header("Retry-After", "1")
        .body(norito::json::to_vec(&envelope)?)?)
}

fn generation_two() -> SccpGenerationV1 {
    let policy = SccpParametersV1::taira_default();
    SccpGenerationV1 {
        generation: 2,
        committee_root: [1; 32],
        keys: vec![[2; 48]],
        members: vec![None],
        cause: SccpGenerationCauseV1::KeyChange,
        start_height: TARGET_FIRST,
        start_timestamp_ms: 5,
        start_lc: 5,
        validity_ms: policy.committee_validity_ms,
        deadline_ms: 5 + policy.committee_validity_ms,
        grace_ms: policy.forgery_evidence_grace_ms,
        progress_cap_ms: policy.destination_progress_cap_ms,
        liable_until_lc: 5 + policy.committee_validity_ms + policy.forgery_evidence_grace_ms,
        dest_cleared_lc: None,
        end: None,
        liable: true,
    }
}

#[test]
fn generation_two_busy_repeats_only_its_get_within_the_original_deadline() -> Result<()> {
    let generation = generation_two();
    let success = Response::builder()
        .status(200)
        .header("Content-Type", "application/json")
        .body(norito::json::to_vec(&generation)?)?;
    let (client, transport) = client_for(vec![
        refusal(
            503,
            "sccp_state_busy",
            "The SCCP committed state is temporarily busy.",
        )?,
        success,
    ])?;
    assert_eq!(read_sccp_committee(&client, 2)?, generation);
    let timeouts = transport.timeouts.lock().unwrap();
    assert_eq!(timeouts.len(), 2);
    assert!(timeouts[0] <= client.client().torii_request_timeout());
    assert!(timeouts[1] > Duration::ZERO && timeouts[1] < timeouts[0]);
    Ok(())
}

#[test]
fn generation_two_rejects_a_successful_get_for_another_generation_without_retry() -> Result<()> {
    let mut wrong = generation_two();
    wrong.generation = 1;
    let response = Response::builder()
        .status(200)
        .header("Content-Type", "application/json")
        .body(norito::json::to_vec(&wrong)?)?;
    let (client, transport) = client_for(vec![response])?;
    let error = read_sccp_committee(&client, 2).unwrap_err();
    assert_eq!(
        error.to_string(),
        "SCCP committee response names another generation"
    );
    assert_eq!(transport.timeouts.lock().unwrap().len(), 1);
    Ok(())
}

#[test]
fn certified_handoff_binds_both_generations_and_every_staking_incarnation() -> Result<()> {
    use iroha_sccp::v1::finality::{FLAG_ACTIVE, FLAG_ROTATION, SccpFinalityHeaderFieldsV1};

    let mut accounts = BTreeMap::new();
    for seed in 1..=7_u8 {
        let voter = KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)?;
        let owner = KeyPair::try_from_seed(vec![seed + 7; 32], Algorithm::Ed25519)?;
        let key: [u8; 48] = voter.public_key().try_to_bytes()?.1.try_into().unwrap();
        accounts.insert(key, AccountId::new(owner.public_key().clone()));
    }
    let keys = accounts.keys().copied().collect::<Vec<_>>();
    // Incumbents are interleaved with new voters in the successor's key order.
    let old_keys = keys.iter().step_by(2).copied().collect::<Vec<_>>();
    let registrations = accounts
        .into_iter()
        .map(|(key, validator)| {
            let activation_height = if old_keys.contains(&key) {
                1
            } else {
                TARGET_FIRST
            };
            (
                key,
                SccpGenerationMemberV1 {
                    lane_id: LaneId::SINGLE,
                    validator,
                    activation_height,
                },
            )
        })
        .collect::<BTreeMap<_, _>>();
    let fields = SccpFinalityHeaderFieldsV1 {
        height: CUTOFF,
        timestamp_ms: 5,
        flags: FLAG_ACTIVE | FLAG_ROTATION,
        generation: 1,
        committee_root: committee_root(&old_keys).unwrap(),
        validity_ms: SccpParametersV1::taira_default().committee_validity_ms,
        next_committee_root: committee_root(&keys).unwrap(),
        ..Default::default()
    };
    let handoff = SccpFinalityHeaderV1::from_fields(&fields)?;
    let members = |keys: &[[u8; 48]]| {
        keys.iter()
            .map(|key| registrations.get(key).cloned())
            .collect()
    };
    let initial = SccpGenerationV1 {
        generation: 1,
        committee_root: fields.committee_root,
        members: members(&old_keys),
        keys: old_keys,
        cause: SccpGenerationCauseV1::Genesis,
        start_height: 1,
        start_timestamp_ms: 2,
        start_lc: 2,
        deadline_ms: 2 + fields.validity_ms,
        liable_until_lc: 2
            + fields.validity_ms
            + SccpParametersV1::taira_default().forgery_evidence_grace_ms,
        ..generation_two()
    };
    let original = SccpGenerationV1 {
        dest_cleared_lc: Some(fields.timestamp_ms),
        end: Some(SccpGenerationEndV1 {
            end_height: CUTOFF,
            end_timestamp_ms: fields.timestamp_ms,
            next_committee_root: fields.next_committee_root,
            successor_validity_ms: fields.validity_ms,
        }),
        ..initial.clone()
    };
    let next = SccpGenerationV1 {
        committee_root: fields.next_committee_root,
        members: members(&keys),
        keys,
        ..generation_two()
    };
    let records = [original, next];
    let times = || (1..=CUTOFF).map(|height| (height, if height == 1 { 2 } else { 5 }));
    let verify = |records: &[SccpGenerationV1]| {
        verify_generation_handoff(&handoff, &initial, records, &registrations, times())
    };
    verify(&records)?;
    for missing in [1, CUTOFF / 2, CUTOFF] {
        assert!(
            verify_generation_handoff(
                &handoff,
                &initial,
                &records,
                &registrations,
                times().filter(|(height, _)| *height != missing),
            )
            .is_err()
        );
    }
    let reject = |alter: fn(&mut [SccpGenerationV1; 2])| {
        let mut malformed = records.clone();
        alter(&mut malformed);
        assert!(verify(&malformed).is_err());
    };
    reject(|g| g[0].members.swap(0, 1));
    reject(|g| g[0].dest_cleared_lc = None);
    reject(|g| {
        g[1].start_lc -= 1;
        g[1].liable_until_lc -= 1;
        g[0].dest_cleared_lc = Some(g[1].start_lc);
    });
    reject(|g| g[0].end.as_mut().unwrap().next_committee_root[0] ^= 1);
    reject(|g| g[0].end.as_mut().unwrap().end_timestamp_ms += 1);
    reject(|g| g[0].end.as_mut().unwrap().successor_validity_ms += 1);
    reject(|g| g[1].generation = 1);
    reject(|g| g[1].committee_root[0] ^= 1);
    reject(|g| g[1].keys.swap(0, 1));
    reject(|g| g[1].members.swap(0, 2));
    reject(|g| g[1].members[0] = None);
    reject(|g| g[1].members[0].as_mut().unwrap().activation_height = TARGET_FIRST);
    reject(|g| g[1].members[1].as_mut().unwrap().activation_height = 1);
    reject(|g| g[1].members[1].as_mut().unwrap().lane_id = LaneId::new(1));
    reject(|g| g[1].validity_ms += 1);
    reject(|g| g[1].progress_cap_ms += 1);
    reject(|g| g[1].deadline_ms -= 1);
    reject(|g| g[1].liable_until_lc -= 1);
    reject(|g| g[1].liable = false);
    reject(|g| g[1].end = g[0].end);
    Ok(())
}

#[test]
fn missing_pruned_and_unavailable_generations_do_not_repeat_the_get() -> Result<()> {
    for (status, code) in [
        (404, "sccp_not_found"),
        (410, "sccp_pruned"),
        (503, "sccp_unavailable"),
        (503, "sccp_capacity"),
    ] {
        let response = refusal(status, code, "retained source refused the read")?;
        let body = response.body().clone();
        let (client, transport) = client_for(vec![response])?;
        let failure = read_sccp_committee(&client, 2).unwrap_err();
        assert!(
            matches!(failure.downcast_ref::<iroha::Error>(), Some(iroha::Error::Http {
            operation: "sccp.committee.read", status: actual, body: retained, ..
        }) if *actual == status && *retained == body)
        );
        assert_eq!(transport.timeouts.lock().unwrap().len(), 1);
    }
    Ok(())
}
