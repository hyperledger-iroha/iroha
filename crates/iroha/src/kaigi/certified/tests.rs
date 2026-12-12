//! Signed transport and keyed World proofs for private media admission.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};

use iroha_data_model::{
    Registrable,
    kaigi::{
        KaigiParticipantCommitment, KaigiParticipantNullifier, scalar::KaigiAuthorizationScalarV1,
    },
    prelude::Json,
    runtime::{
        definition::{
            DefinitionDescriptorV1, DefinitionId, ProjectionV1, RootSelectionV1, SchemaV1,
            StorageDescriptorV1, StorageShapeV1,
        },
        keyed_state::profile_id,
    },
    sumeragi_finality::{
        KeyedStateRowV1, KeyedStateRowsV1, keyed_state::KeyedStateTreeV1,
        test_fixtures::NativeFinalityFixture,
    },
};
use iroha_service_model::soranet::{AnonymityPolicy, RolloutPhase};

use super::*;
use crate::{
    client::Client,
    config::{Config, HttpTransportPolicy},
    http::{HttpTransport, Response, TransportFuture, TransportRequest},
    kaigi::{
        NetworkId,
        tests::{account, connect, key, network, room},
    },
};

fn schema() -> SelectedStateSchemaV1 {
    let definitions: BTreeMap<_, _> = [
        (DOMAINS, codec::<DomainId>(), codec::<Domain>()),
        (ACCOUNTS, codec::<AccountId>(), codec::<AccountValue>()),
    ]
    .into_iter()
    .map(|(namespace, key, value)| {
        let descriptor = DefinitionDescriptorV1::Storage(StorageDescriptorV1 {
            namespace: namespace.into(),
            shape: StorageShapeV1::Table {
                key: SchemaV1::Codec(key),
            },
            value: SchemaV1::Codec(value),
            initial: None,
            invariants: [1; 32],
            projection: ProjectionV1::BareNorito,
        });
        (descriptor.id().unwrap(), descriptor)
    })
    .collect();
    let selection = RootSelectionV1 {
        kernel: DefinitionId([1; 32]),
        commitment_profile: profile_id(),
        services_profile: DefinitionId([2; 32]),
        installed_storage: definitions.keys().copied().collect(),
        active: vec![],
        bindings: vec![],
        restrictions: vec![],
        completion_closures: vec![],
    };
    SelectedStateSchemaV1::from_selection(&selection, &definitions).unwrap()
}

fn private_room() -> KaigiRecord {
    let mut call = room(&key(1), &key(2));
    let scalar = |n| KaigiAuthorizationScalarV1::from_le_bytes([n; 32]).unwrap();
    call.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
    call.participants.clear();
    call.host_commitment = Some(KaigiParticipantCommitment {
        commitment: scalar(1),
    });
    call.private_participation
        .commit_join(&account(&key(2)), 1, scalar(2))
        .unwrap();
    call.push_commitment(KaigiParticipantCommitment {
        commitment: scalar(2),
    });
    for n in [3, 4] {
        call.push_nullifier(KaigiParticipantNullifier { digest: scalar(n) });
    }
    call
}

fn domain_bytes(record: &KaigiRecord) -> Vec<u8> {
    let mut domain = Domain::new(record.id.domain_id.clone()).build(&record.host);
    domain.metadata_mut().insert(
        kaigi_metadata_key(&record.id.call_name).unwrap(),
        Json::try_new(record).unwrap(),
    );
    domain.encode()
}

// Certify the actual tree root. Only the HTTP delivery of the witnesses is mocked.
#[inline(never)]
fn evidence(
    chain: &mut NativeFinalityFixture,
    schema: &SelectedStateSchemaV1,
    record: &KaigiRecord,
    member_registered: bool,
) -> (Box<VerifiedSumeragiBlock>, [KeyedStateRowsV1; 2]) {
    let mut tree = KeyedStateTreeV1::new(
        schema.digest(),
        &iroha_allocation::AllocationBudget::new(1024 * 1024),
    );
    let domain = StateKeyV1 {
        table: DOMAINS.into(),
        key: record.id.domain_id.encode(),
    };
    tree.replace(&domain, Some(&domain_bytes(record))).unwrap();
    let mut accounts = [1, 2].map(|seed| StateKeyV1 {
        table: ACCOUNTS.into(),
        key: account(&key(seed)).encode(),
    });
    let value = AccountValue::new(Default::default()).encode();
    tree.replace(&accounts[0], Some(&value)).unwrap();
    if member_registered {
        tree.replace(&accounts[1], Some(&value)).unwrap();
    }
    accounts.sort_unstable();
    let block = chain.block_with_submitted_work(chain.next_header());
    let cert = chain.certify_with_world_root(block, tree.root());
    let tip = Box::new(chain.verifier().verify_retained_decision(&cert).unwrap());
    let proof = |keys: &[StateKeyV1]| KeyedStateRowsV1 {
        height: tip.height(),
        block_hash: tip.header().hash(),
        schema_hash: schema.digest(),
        rows: keys
            .iter()
            .map(|k| KeyedStateRowV1 {
                position: k.clone(),
                value: tree.get(k).map(<[u8]>::to_vec),
                witness: tree.prove(k).unwrap(),
            })
            .collect(),
    };
    let rows = [proof(&[domain]), proof(&accounts)];
    (tip, rows)
}

#[derive(Debug, Default)]
struct Gateway(Mutex<VecDeque<Vec<u8>>>);

impl Gateway {
    fn push(&self, rows: &KeyedStateRowsV1) {
        self.0
            .lock()
            .unwrap()
            .push_back(norito::encode_canonical(rows).unwrap());
    }
}

impl HttpTransport for Gateway {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        panic!("the reader must use the asynchronous account transport")
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        Box::pin(async move {
            assert!(
                request
                    .headers
                    .iter()
                    .any(|(k, _)| k.as_str() == "x-iroha-signature")
            );
            let payload = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected proof request");
            Ok(Response::builder()
                .status(200)
                .header("content-type", "application/x-norito")
                .body(payload)
                .unwrap())
        })
    }
}

fn client(chain: &str, network_id: NetworkId, gateway: Arc<Gateway>) -> AccountClient {
    Client::builder(Config {
        chain: chain.parse().unwrap(),
        network_id,
        account: account(&key(1)),
        key_pair: key(1),
        account_chain_discriminant: iroha_torii_shared::MINAMOTO_CHAIN_DISCRIMINANT,
        basic_auth: None,
        api_token: None,
        torii_api_url: "http://127.0.0.1:8080/".parse().unwrap(),
        torii_request_timeout: crate::config::DEFAULT_TORII_REQUEST_TIMEOUT,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(5),
        transaction_add_nonce: false,
        sorafs_alias_cache: crate::client::default_alias_policy(),
        sorafs_anonymity_policy: AnonymityPolicy::GuardPq,
        http_transport_policy: HttpTransportPolicy::Ordinary,
        sorafs_rollout_phase: RolloutPhase::Default,
    })
    .http_transport(gateway)
    .build()
    .unwrap()
    .account_client()
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn certified_signers_allow_media_and_any_failed_refresh_revokes_the_view() {
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-certified", 10));
    let schema = schema();
    let record = private_room();
    let gateway = Arc::new(Gateway::default());
    let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
    let mut reader = CertifiedKaigiMediaRoster::new(&bound, record.id.clone());
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));
    let (first, [domain, accounts]) = evidence(&mut chain, &schema, &record, true);
    let foreign = client(chain.chain_id(), network(9), gateway.clone());
    let mut wrong_network = CertifiedKaigiMediaRoster::new(&foreign, record.id.clone());
    assert!(matches!(
        wrong_network.refresh(&first, &schema).await,
        Err(CertifiedRosterError::Scope)
    ));
    let mut forged_domain = domain.clone();
    forged_domain.rows[0].value.as_mut().unwrap().push(0);
    gateway.push(&forged_domain);
    assert!(matches!(
        reader.refresh(&first, &schema).await,
        Err(CertifiedRosterError::Proof(_))
    ));
    gateway.push(&domain);
    gateway.push(&accounts);
    let view = reader.refresh(&first, &schema).await.unwrap();
    assert_eq!(view.ledger_ms, first.header().creation_time_ms);
    let (mut tx, mut rx) = connect(view, &key(1), &key(2));
    let packet = tx.seal(view, b"verified").unwrap();
    assert_eq!(
        rx.open(reader.view().unwrap(), &packet).unwrap(),
        b"verified"
    );

    let mut forged = accounts.clone();
    forged.rows[0].value = None;
    gateway.push(&domain);
    gateway.push(&forged);
    assert!(matches!(
        reader.refresh(&first, &schema).await,
        Err(CertifiedRosterError::Proof(_))
    ));
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));

    gateway.push(&domain);
    gateway.push(&accounts);
    reader.refresh(&first, &schema).await.unwrap();
    let (second, [new_domain, absence]) = evidence(&mut chain, &schema, &record, false);
    gateway.push(&new_domain);
    gateway.push(&absence);
    assert!(matches!(
        reader.refresh(&second, &schema).await,
        Err(CertifiedRosterError::Signer)
    ));
    assert!(matches!(
        reader.refresh(&first, &schema).await,
        Err(CertifiedRosterError::Stale)
    ));
    assert!(matches!(
        reader.view(),
        Err(CertifiedRosterError::Unavailable)
    ));
    assert!(gateway.0.lock().unwrap().is_empty());
}

#[test]
fn exact_private_record_requires_matching_domain_and_active_ledger_time() {
    let mut record = private_room();
    let bytes = domain_bytes(&record);
    let mut other = record.id.clone();
    other.domain_id = DomainId::try_new("other", "universal").unwrap();
    assert!(matches!(
        decode_call(&other, &bytes, 10),
        Err(CertifiedRosterError::Record)
    ));
    for ledger_ms in [9, record.expires_at_ms()] {
        assert!(matches!(
            decode_call(&record.id, &bytes, ledger_ms),
            Err(CertifiedRosterError::Media(KaigiMediaError::Inactive))
        ));
    }
    let mut malformed = record.clone();
    malformed.nullifier_log.clear();
    assert!(matches!(
        decode_call(&record.id, &domain_bytes(&malformed), 10),
        Err(CertifiedRosterError::Record)
    ));
    let mut unpriced = record.clone();
    unpriced.total_billed_gas = 1;
    assert!(matches!(
        decode_call(&record.id, &domain_bytes(&unpriced), 10),
        Err(CertifiedRosterError::Record)
    ));
    record.ended_at_ms = Some(10);
    assert!(matches!(
        decode_call(&record.id, &domain_bytes(&record), 10),
        Err(CertifiedRosterError::Media(KaigiMediaError::Inactive))
    ));
    let transparent = room(&key(1), &key(2));
    assert!(matches!(
        decode_call(&record.id, &domain_bytes(&transparent), 10),
        Err(CertifiedRosterError::Record)
    ));
}

#[test]
fn exact_codecs_and_account_read_limits_are_enforced() {
    assert!(matches!(
        check_table::<AccountId, Domain>(&schema(), ACCOUNTS),
        Err(CertifiedRosterError::Schema)
    ));
    let rows = |size| {
        vec![
            StateKeyV1 {
                table: ACCOUNTS.into(),
                key: vec![0; size]
            };
            MAX_STATE_PROOF_ROWS_V1 + 1
        ]
    };
    assert_eq!(batch_len(&rows(8)).unwrap(), MAX_STATE_PROOF_ROWS_V1);
    assert!(matches!(batch_len(&[]), Err(CertifiedRosterError::Signer)));
    assert_eq!(batch_len(&rows(MAX_STATE_PROOF_KEY_BYTES_V1)).unwrap(), 7);
    assert!(matches!(
        batch_len(&rows(MAX_STATE_PROOF_KEY_BYTES_V1 + 1)),
        Err(CertifiedRosterError::Signer)
    ));
}
