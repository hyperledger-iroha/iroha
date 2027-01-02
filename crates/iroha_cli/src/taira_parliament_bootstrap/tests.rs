//! Signing, context binding and artifact custody of the one Parliament bootstrap certificate,
//! over the change set drafted from the candidate scoped-read selection.

use std::collections::BTreeMap;

use super::*;
use crate::taira_read_scope::tests::{CANDIDATE_SCOPED, candidate_keyed};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::governance::anonymous_ballot::TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1;
use iroha_data_model::runtime::{
    definition::{DefinitionDescriptorV1, DefinitionId, RootSelectionV1},
    lifecycle::{RestrictionKindV1, SelectionTransitionV1},
};
use tempfile::TempDir;

struct Fixture {
    directory: TempDir,
    context: ContextArgs,
    roster: Vec<PeerId>,
    keys: Vec<KeyPair>,
    now_ms: u64,
}

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([seed; 32])))
}

#[test]
fn runtime_proposer_requires_a_taira_i105_literal() {
    let key = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519);
    let account = AccountId::new(key.public_key().clone());
    let taira = account
        .to_i105_for_discriminant(iroha_torii_shared::TAIRA_CHAIN_DISCRIMINANT)
        .unwrap();
    assert_eq!(parse_runtime_proposer(&taira).unwrap(), account);
    assert!(parse_runtime_proposer(&account.to_i105_for_discriminant(0x02f1).unwrap()).is_err());
    assert!(parse_runtime_proposer("proposer@taira").is_err());
}

/// Apply the candidate's scoped-read transition and retain its published definitions.
fn scoped_candidate() -> (
    RootSelectionV1,
    BTreeMap<DefinitionId, DefinitionDescriptorV1>,
) {
    use iroha_core::runtime::state_scope_permission;
    let network = network(1);
    let (keyed, mut published) = candidate_keyed(network);
    let scoped = state_scope_permission::activation(&keyed, &published, network, 5, [1; 32])
        .unwrap()
        .apply(&keyed, &published)
        .unwrap();
    published.extend(scoped.published);
    assert_eq!(scoped.selection.id().unwrap().to_string(), CANDIDATE_SCOPED);
    (scoped.selection, published)
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut keys = (1..=4)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    keys.sort_by_key(|key| {
        iroha_core::sumeragi::schedule::consensus_key(&PeerId::new(key.public_key().clone()))
            .expect("native consensus key")
    });
    let roster = keys
        .iter()
        .map(|key| PeerId::new(key.public_key().clone()))
        .collect::<Vec<_>>();
    let roster_bytes = norito::json::to_vec(&roster).expect("roster JSON");
    let roster_path = directory.path().join("roster.json");
    write_new(&roster_path, &roster_bytes).expect("roster file");
    let (selection, published) = scoped_candidate();
    let change_set = iroha_core::runtime::release_catalog()
        .unwrap()
        .activation(
            "iroha.governance.parliament.anonymous.v1",
            &selection,
            &published,
            network(1),
            100,
            [0x27; 32],
        )
        .expect("the family's activation over the candidate selection");
    let change_set_bytes = norito::json::to_vec(&change_set).expect("change set JSON");
    let change_set_path = directory.path().join("change-set.json");
    write_new(&change_set_path, &change_set_bytes).expect("change set file");
    let now_ms = 1_000_000;
    let context = ContextArgs {
        chain_id: ChainId::from("fc56984b-2be7-431d-840e-21514d1883f0"),
        network_id: network(1),
        operation_id_hex: [0x43; 32],
        notice_blocks: 64,
        notice_ms: 0,
        notice_approval_cushion_ms: 0,
        expires_at_unix_ms: now_ms + 3_600_000,
        authorization_digest_hex: TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        release_digest_hex: [0x44; 32],
        source_closure_digest_hex: [0x45; 32],
        runtime_proposer: AccountId::new(
            KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        ),
        change_set_json: change_set_path,
        change_set_blake3_hex: *blake3::hash(&change_set_bytes).as_bytes(),
        roster: roster_path,
        roster_blake3_hex: *blake3::hash(&roster_bytes).as_bytes(),
    };
    Fixture {
        directory,
        context,
        roster,
        keys,
        now_ms,
    }
}

#[test]
fn expanded_change_set_json_keeps_its_pin_and_canonical_size_check() {
    let mut fixture = fixture();
    let expected =
        prepare(&fixture.context, &fixture.roster, fixture.now_ms).expect("original plan");
    let path = &fixture.context.change_set_json;
    let mut bytes = std::fs::read(path).unwrap();
    bytes.resize(MAX_CERTIFICATE_BYTES + 1, b' ');
    std::fs::write(path, &bytes).unwrap();
    assert!(
        prepare(&fixture.context, &fixture.roster, fixture.now_ms).is_err(),
        "altered input must still match the reviewed pin"
    );
    fixture.context.change_set_blake3_hex = *blake3::hash(&bytes).as_bytes();
    let actual = prepare(&fixture.context, &fixture.roster, fixture.now_ms)
        .expect("expanded JSON of the same plan");
    assert_eq!(actual, expected);
    assert!(norito::canonical_frame_len(&actual).unwrap() <= MAX_CERTIFICATE_BYTES);
}

fn shares(
    fixture: &Fixture,
    draft: &TairaParliamentBootstrapPlanV1,
) -> Vec<ParliamentBootstrapSignatureShare> {
    (0..4)
        .map(|index| {
            sign(
                draft,
                &fixture.roster,
                index,
                fixture.keys[usize::from(index)].private_key(),
            )
            .expect("share")
        })
        .collect()
}

#[test]
fn the_candidate_draft_activates_the_family_and_closes_timed_ovn_admission() {
    let fixture = fixture();
    let draft = prepare(&fixture.context, &fixture.roster, fixture.now_ms).expect("draft");
    assert_eq!(draft.change_set.predecessor.to_string(), CANDIDATE_SCOPED);
    let closed = draft
        .change_set
        .transitions
        .iter()
        .filter(|transition| {
            matches!(
                transition,
                SelectionTransitionV1::Restrict {
                    restriction: RestrictionKindV1::AdmissionClosed,
                    ..
                }
            )
        })
        .count();
    assert_eq!(closed, 2);
}

#[test]
fn the_certificate_requires_all_four_and_the_named_authorization() {
    let fixture = fixture();
    let draft = prepare(&fixture.context, &fixture.roster, fixture.now_ms).expect("draft");
    let shares = shares(&fixture, &draft);
    let certificate = assemble(
        draft.clone(),
        vec![
            shares[2].clone(),
            shares[0].clone(),
            shares[3].clone(),
            shares[1].clone(),
        ],
    )
    .expect("all four seats");
    certificate.verify().expect("verifies");
    assert!(assemble(draft.clone(), shares[..3].to_vec()).is_err());
    let mut repeated = shares.clone();
    repeated[3] = repeated[0].clone();
    assert!(assemble(draft.clone(), repeated).is_err());
    // A key outside its seat cannot sign it.
    assert!(sign(&draft, &fixture.roster, 0, fixture.keys[1].private_key()).is_err());
    // Another owner authorization never prepares.
    let mut other = fixture.context.clone();
    other.authorization_digest_hex = [0x46; 32];
    assert!(prepare(&other, &fixture.roster, fixture.now_ms).is_err());
    other.authorization_digest_hex = iroha_data_model::governance::anonymous_ballot::TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1;
    assert!(prepare(&other, &fixture.roster, fixture.now_ms).is_err());
    // The operator rule of a later network holds on the Taira chain only.
    other.authorization_digest_hex = iroha_data_model::governance::anonymous_ballot::GENESIS_OPERATOR_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1;
    other.chain_id = ChainId::from("another-chain");
    assert!(prepare(&other, &fixture.roster, fixture.now_ms).is_err());
    other.chain_id = fixture.context.chain_id.clone();
    let later = prepare(&other, &fixture.roster, fixture.now_ms).expect("a later Taira network");
    assert_eq!(later.runtime_proposer, other.runtime_proposer);
    // An expired plan never prepares.
    assert!(
        prepare(
            &fixture.context,
            &fixture.roster,
            fixture.context.expires_at_unix_ms
        )
        .is_err()
    );
    // The assembled instruction is the sole schedule of a transaction.
    let instruction = InstructionBox::from(ScheduleTairaParliamentBootstrapV1 { certificate });
    assert_eq!(
        iroha_data_model::isi::instruction_wire_id(&instruction),
        Some(ScheduleTairaParliamentBootstrapV1::WIRE_ID)
    );
}

#[test]
fn signing_refuses_a_draft_that_differs_from_its_pins() {
    let fixture = fixture();
    let draft = prepare(&fixture.context, &fixture.roster, fixture.now_ms).expect("draft");
    let bytes = draft.to_bytes().expect("encode draft");
    let path = fixture.directory.path().join("draft.to");
    write_new(&path, &bytes).expect("draft file");
    let args = DraftArgs {
        context: fixture.context.clone(),
        draft: path.clone(),
        draft_blake3_hex: *blake3::hash(&bytes).as_bytes(),
    };
    args.load(fixture.now_ms).expect("pinned draft");
    let mut proposer = fixture.context.clone();
    proposer.runtime_proposer = AccountId::new(
        KeyPair::from_seed(vec![8; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let changed = DraftArgs {
        context: proposer,
        draft: path,
        draft_blake3_hex: *blake3::hash(&bytes).as_bytes(),
    };
    assert!(changed.load(fixture.now_ms).is_err());
}
