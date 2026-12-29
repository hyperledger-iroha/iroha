//! Public historical TON registration and synthetic transfer/committee rows.
use super::*;
use iroha_adoption_import::retired_controller;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    governance::types::ProposalKind,
    sccp::{
        governance::SccpGovernanceActionV1, params::SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
        registry::SccpRouteActivationV1,
    },
    sumeragi_finality::certified_result::committee_root,
};
use iroha_sccp::v1::payload::SccpTransferPayloadV1;
use sha2::{Digest, Sha256};

const NETWORK: SccpNetworkV1 = SccpNetworkV1::TonTestnet;
fn signer(n: u8) -> AccountController {
    AccountController::single(
        KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}
fn accounts() -> Addresses {
    [1, 2]
        .map(|n| {
            let c = signer(n);
            let old = retired_literal(&literal(&c).unwrap(), TAIRA_DISCRIMINANT).unwrap();
            let new = AccountId::new(c.single_signatory().unwrap().clone());
            (old, new.to_string())
        })
        .into()
}

fn original_route() -> RetiredRoute {
    let wire = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/taira_parliament/effects/proposal-18071.bin"
    ));
    let ProposalKind::SccpRouteGovernance(input) =
        ProposalKind::decode_all(&mut wire.as_slice()).unwrap()
    else {
        panic!("expected SCCP proposal");
    };
    let SccpGovernanceActionV1::RegisterRoute(action) = &input.proposal.actions[2] else {
        panic!("expected route");
    };
    let mut revision = SccpRouteRevisionV1::staged(
        action.revision,
        action.deployment,
        action.initial_committee,
        action.max_wrapped_supply,
        18_071,
    );
    revision.activation = SccpRouteActivationV1::Bidirectional;
    revision.ever_activated = true;
    revision.next_outbound_nonce = 1;
    let route = RetiredRoute {
        network: NETWORK,
        route_id: route_id_for(NETWORK).unwrap().into(),
        escrow: retired_controller(&escrow(&Addresses::new(), NETWORK).unwrap().0).unwrap(),
        stranded: 0,
        revisions: BTreeMap::from([(1, revision)]),
    };
    // Independent authenticated route-row digest in taira_parliament/effects/tests.rs.
    assert_eq!(
        hex::encode(Sha256::digest(route.encode())),
        "b407daf94511ede6ffb7ec0d2390a73bd30ab71846052de5f8643adb578d29f1"
    );
    route
}

fn message(sender: AccountController) -> ([u8; 32], RetiredOutbound) {
    let mut recipient = vec![0; 36];
    recipient[4] = 7;
    let payload = SccpTransferPayloadV1::outbound(
        NETWORK,
        0,
        1,
        1234,
        23,
        literal(&sender).unwrap(),
        recipient,
    )
    .unwrap();
    let id = payload.message_id(&TAIRA_NETWORK_ID_V1).unwrap();
    (
        id,
        RetiredOutbound {
            network: NETWORK,
            revision: 1,
            nonce: 0,
            height: 22_000,
            commitment_index: 0,
            deadline_ms: 1234,
            sender,
            amount: 23,
            payload: payload.encode().unwrap(),
            leaf: hashes::transfer_leaf(&id, &original_route().revisions[&1].destination_word),
            status: SccpOutboundStatusV1::Recorded,
        },
    )
}

fn fixture_generation() -> RetiredGeneration {
    let mut keys: Vec<[u8; 48]> = (1..=4)
        .map(|n| {
            let pair = KeyPair::from_seed(vec![n; 32], Algorithm::BlsNormal);
            pair.public_key()
                .try_to_bytes()
                .unwrap()
                .1
                .try_into()
                .unwrap()
        })
        .collect();
    keys.sort_unstable();
    RetiredGeneration {
        generation: 1,
        committee_root: committee_root(&keys).unwrap(),
        keys,
        members: vec![
            None,
            Some(RetiredMember {
                lane_id: LaneId::SINGLE,
                validator: signer(1),
                activation_height: 1,
            }),
            None,
            None,
        ],
        cause: SccpGenerationCauseV1::Genesis,
        start_height: 1,
        start_timestamp_ms: 100,
        start_lc: 100,
        validity_ms: 10,
        deadline_ms: 110,
        grace_ms: SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
        progress_cap_ms: 10,
        liable_until_lc: 110 + SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
        dest_cleared_lc: None,
        end: None,
    }
}

fn raw(k: &impl Encode, v: &impl Encode, prior: bool) -> String {
    let row = format!(
        r#"{{"key":{{"encoded_hex":"{}"}},"value":{{"encoded_hex":"{}"}}}}"#,
        hex::encode(k.encode()),
        hex::encode(v.encode())
    );
    let undo = if prior {
        row.clone()
    } else {
        format!(
            r#"{{"key":{{"encoded_hex":"{}"}},"value":null}}"#,
            hex::encode(k.encode())
        )
    };
    format!(r#"{{"revert":[{undo}],"blocks":[{row}]}}"#)
}

fn donor(id: &[u8; 32], msg: &RetiredOutbound) -> String {
    format!(
        r#"{{"sccp_routes":{},"other":{{"z":3,"a": "opaque"}},"sccp_outbound_messages":{},"sccp_committee_generations":{}}}"#,
        raw(&NETWORK, &original_route(), true),
        raw(id, msg, true),
        raw(&1u64, &fixture_generation(), false)
    )
}

#[test]
fn historical_route_and_both_images_retain_original_transfer_bytes() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let (id, msg) = message(signer(1));
    let raw = donor(&id, &msg);
    let new = convert(&raw, &ids).unwrap();
    let positions = spans(&new).unwrap();
    let read = |name: &str| json::from_str::<Storage>(&new[positions[name].clone()]).unwrap();
    assert_eq!(&new[positions["other"].clone()], r#"{"z":3,"a": "opaque"}"#);
    let outbox = read(OUTBOX);
    for image in [&outbox.blocks, &outbox.revert] {
        assert_eq!(image[0].key.read::<[u8; 32]>().unwrap(), id);
        let converted = image[0]
            .value
            .as_ref()
            .unwrap()
            .read::<SccpOutboundMessageRecordV1>()
            .unwrap();
        assert_eq!(converted.payload, msg.payload);
        assert_eq!(converted.leaf, msg.leaf);
        assert!(converted.sender.is_bound_to(&signer(1)));
    }
    let routes = read(ROUTES);
    for image in [&routes.blocks, &routes.revert] {
        let route = image[0]
            .value
            .as_ref()
            .unwrap()
            .read::<SccpRouteV1>()
            .unwrap();
        assert_eq!(route.escrow, escrow(&ids, NETWORK).unwrap().1);
        assert_eq!(route.revisions, original_route().revisions);
    }
    let generations = read(GENERATIONS);
    assert!(generations.revert[0].value.is_none());
    let generation = generations.blocks[0]
        .value
        .as_ref()
        .unwrap()
        .read::<SccpCommitteeGenerationV1>()
        .unwrap();
    assert!(generation.members[0].is_none());
    assert!(
        generation.members[1]
            .as_ref()
            .unwrap()
            .validator
            .is_bound_to(&signer(1))
    );
    assert!(convert(&new, &ids).is_err());
}

#[test]
fn transfer_review_rederives_owner_and_requires_unchanged_burn_and_refund_state() {
    use iroha_data_model::sccp::{
        inbound::{
            SccpInboundRecordV1, SccpInboundStatusV1, SccpPendingReasonV1, SccpSourceLocatorV1,
        },
        outbound::SccpStatusHeightV1,
    };
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let (id, mut msg) = message(signer(1));
    msg.height = 21_679;
    let stable = |s: String| {
        let (_, blocks) = s.split_once(",\"blocks\":").unwrap();
        format!("{{\"revert\":[],\"blocks\":{blocks}")
    };
    let stores = |outbox: String, burns: &str| {
        format!(
            r#"{{"sccp_outbound_messages":{outbox},"sccp_outbound_by_nonce":{{}},"sccp_block_leaves":{{}},"sccp_inbound_messages":{burns}}}"#
        )
    };
    let empty = r#"{"revert":[],"blocks":[]}"#;
    let old = stable(raw(&id, &msg, true));
    let source = stores(old.clone(), empty);
    let mut mapped = outbound(&ids, &id, msg).unwrap();
    let project = |row: &SccpOutboundMessageRecordV1| stable(raw(&id, row, true));
    let target = stores(project(&mapped), empty);
    assert_eq!(verify_transfers(&source, &target), Ok(()));
    assert_eq!(
        verify_transfers(
            &source,
            &target.replace("\"sccp_block_leaves\":{}", "\"sccp_block_leaves\":null")
        ),
        Err(657)
    );
    assert_eq!(
        verify_transfers(&source, &stores(raw(&id, &mapped, true), empty)),
        Err(656)
    );
    let pending = SccpInboundRecordV1 {
        network: NETWORK,
        revision: 1,
        payload: vec![0; 32],
        source_locator: SccpSourceLocatorV1 {
            source_height: 2,
            block_hash: [1; 32],
            index_in_block: 0,
        },
        proven_at_height: 21_694,
        fee_due: 1,
        status: SccpInboundStatusV1::pending(SccpPendingReasonV1::Held),
    };
    let burns = stable(raw(&[3u8; 32], &pending, true));
    assert_eq!(
        verify_transfers(&stores(old, &burns), &stores(project(&mapped), &burns)),
        Err(658)
    );
    mapped.sender = controller(&ids, &signer(2)).unwrap();
    assert_eq!(
        verify_transfers(&source, &stores(project(&mapped), empty)),
        Err(656)
    );
    mapped.sender = controller(&ids, &signer(1)).unwrap();
    mapped.status = SccpOutboundStatusV1::Refunded(SccpStatusHeightV1 { height: 22_436 });
    assert_eq!(
        verify_transfers(&source, &stores(project(&mapped), empty)),
        Err(656)
    );
}

#[test]
fn payload_sender_key_and_commitment_must_all_agree() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let (mut id, mut msg) = message(signer(1));
    msg.sender = signer(2);
    assert_eq!(convert(&donor(&id, &msg), &ids), Err(626));
    msg.sender = signer(1);
    id[0] ^= 1;
    assert_eq!(convert(&donor(&id, &msg), &ids), Err(626));
    id[0] ^= 1;
    msg.leaf[0] ^= 1;
    assert_eq!(convert(&donor(&id, &msg), &ids), Err(628));
}

/// Signer 1 is a validator of the committee as well, so signer 2 sends here.
#[test]
fn a_transfer_outlives_its_sender() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (id, msg) = message(signer(2));
    let store = donor(&id, &msg);
    let expected = convert(&store, &accounts()).unwrap();
    let old = retired_literal(&literal(&signer(2)).unwrap(), TAIRA_DISCRIMINANT).unwrap();
    // The sender removed its account.
    let mut ids = accounts();
    ids.remove(&old);
    assert_eq!(convert(&store, &ids).as_ref(), Ok(&expected));
    // The sender has another key, and the history of its alias names the account of today.
    let other = controller(&ids, &signer(1)).unwrap().to_string();
    ids.insert(old, other);
    assert_eq!(convert(&store, &ids), Ok(expected));
}

#[test]
fn rejects_unbound_members_and_wrong_escrow_but_keeps_authenticated_bounces() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let mut route_row = original_route();
    let (id, msg) = message(route_row.escrow.clone());
    let bounce = outbound(&ids, &id, msg).unwrap();
    assert_eq!(bounce.sender, escrow(&ids, NETWORK).unwrap().1);
    route_row.escrow = signer(2);
    assert!(matches!(route(&ids, &NETWORK, route_row), Err(621)));
    assert!(matches!(
        generation(&Addresses::new(), &1, fixture_generation()),
        Err(615)
    ));
    let mut forged = accounts();
    forged.insert(
        retired_literal(&literal(&signer(1)).unwrap(), TAIRA_DISCRIMINANT).unwrap(),
        controller(&ids, &signer(2)).unwrap().to_string(),
    );
    assert!(matches!(
        generation(&forged, &1, fixture_generation()),
        Err(617)
    ));
    let mut forged = fixture_generation();
    forged.committee_root[0] ^= 1;
    assert!(matches!(generation(&ids, &1, forged), Err(623)));
}

#[test]
fn refuses_ambiguous_or_incomplete_envelopes() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let ids = accounts();
    let (id, msg) = message(signer(1));
    let raw = donor(&id, &msg);
    assert_eq!(convert("{}", &ids), Err(638));
    assert!(convert(&raw.replacen("\"other\"", "\"sccp_routes\"", 1), &ids).is_err());
    assert!(
        convert(
            &raw.replacen("\"encoded_hex\":\"", "\"encoded_hex\":\"00", 1),
            &ids
        )
        .is_err()
    );
    assert!(convert(&raw.replacen("\"value\":null", "\"value\":{}", 1), &ids).is_err());
}

#[test]
fn both_governance_subjects_are_checked_on_both_cuts() {
    use iroha_data_model::sccp::governance::SccpGovernanceSubjectV1 as Subject;
    let route = raw(&Subject::Route(NETWORK), &2u64, true);
    let client = raw(&Subject::LightClient(NETWORK), &2u64, true);
    let mut store: Storage = json::from_str(&route).unwrap();
    let other: Storage = json::from_str(&client).unwrap();
    let full = |store: &Storage| {
        format!(
            r#"{{"sccp_governance_revisions":{}}}"#,
            json::to_json(store).unwrap()
        )
    };
    assert_eq!(historical_revisions(&full(&store)), Err(643));
    store.blocks.extend(other.blocks);
    store.revert.extend(other.revert);
    assert_eq!(historical_revisions(&full(&store)), Ok([2; 4]));
    store.revert[0].value = None;
    assert_eq!(historical_revisions(&full(&store)), Err(643));
}

#[test]
fn ton_genesis_projection_retains_v2_and_rejects_another_history() {
    use iroha_data_model::sccp::{
        governance::SccpGovernanceSubjectV1 as Subject, light_client::SccpLcProfileActivationV1,
    };
    use iroha_sccp::light_client::profile::COMPILED_CATALOG;
    let ProposalKind::SccpRouteGovernance(proposal) = ProposalKind::decode_all(
        &mut include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/taira_parliament/effects/proposal-18071.bin"
        ))
        .as_slice(),
    )
    .unwrap() else {
        panic!("TON registration")
    };
    let actions = &proposal.proposal.actions;
    let activation = |index: usize| {
        let SccpGovernanceActionV1::ActivateLightClientProfile(a) = &actions[index] else {
            panic!("profile")
        };
        assert_eq!(a.network, NETWORK);
        assert_eq!(a.version as usize, index + 1);
        assert_eq!(
            COMPILED_CATALOG.profile_hash(NETWORK, a.version),
            Some(a.profile_hash)
        );
        SccpLcProfileActivationV1 {
            profile_hash: a.profile_hash,
            activation_height: 18072,
            proposal_id: hex::decode(
                "1aa11c0a5a55fb03845e3c64f5eae3f2cbc31ec85e7699d6afa03a60cc96e9d4",
            )
            .unwrap()
            .try_into()
            .unwrap(),
        }
    };
    let entry = |v: u32, a: &SccpLcProfileActivationV1| Entry {
        key: Blob::write(&(NETWORK, v)).unwrap(),
        value: Some(Blob::write(a).unwrap()),
    };
    let subject = |s| Entry {
        key: Blob::write(&s).unwrap(),
        value: Some(Blob::write(&2u64).unwrap()),
    };
    let revisions = Storage {
        blocks: vec![
            subject(Subject::Route(NETWORK)),
            subject(Subject::LightClient(NETWORK)),
        ],
        revert: vec![],
    };
    let full = |store: &Storage| {
        format!(
            r#"{{"unrelated":[42],"sccp_governance_revisions":{},"sccp_light_client_profiles":{},"suffix":true}}"#,
            json::to_json(&revisions).unwrap(),
            json::to_json(store).unwrap()
        )
    };
    let mut image = Storage {
        blocks: vec![entry(1, &activation(0)), entry(2, &activation(1))],
        revert: vec![],
    };
    let before = full(&image);
    let view = project_profiles(&before).unwrap();
    image.blocks.remove(0);
    assert_eq!(view, full(&image));
    assert_eq!(project_profiles(&view), Err(646));
    image.blocks.insert(0, entry(1, &activation(0)));
    image.revert.push(entry(1, &activation(0)));
    assert_eq!(project_profiles(&full(&image)), Err(646));
    image.revert.clear();
    for index in 0..2 {
        for mutation in 0..3 {
            let mut row = activation(index);
            match mutation {
                0 => row.activation_height += 1,
                1 => row.proposal_id[0] ^= 1,
                _ => row.profile_hash[0] ^= 1,
            }
            image.blocks[index] = entry(index as u32 + 1, &row);
            assert_eq!(project_profiles(&full(&image)), Err(648));
        }
        image.blocks[index] = entry(index as u32 + 1, &activation(index));
    }
    image.blocks.swap(0, 1);
    assert_eq!(project_profiles(&full(&image)), Err(610));
}
