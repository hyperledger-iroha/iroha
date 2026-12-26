//! Negative controls for a migration proposal. Fixture keys cannot approve Taira.

use super::*;
use iroha_crypto::{Hash, HashOf, KeyPair};
use iroha_data_model::runtime::lifecycle::RuntimeNoticeV1;

fn network(genesis: [u8; 32]) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        Hash::from_marked_bytes(genesis).unwrap(),
    ))
}

fn fixture() -> (Statement, [KeyPair; 4]) {
    let keys = std::array::from_fn(|i| {
        KeyPair::from_seed(vec![u8::try_from(i + 1).unwrap(); 32], Algorithm::BlsNormal)
    });
    (
        Statement {
            scope: scope(),
            committee: keys.each_ref().map(|key| key.public_key().clone()),
            runtime_release: [1; 32],
            package_sha256: [2; 32],
            qualification: [3; 32],
        },
        keys,
    )
}

#[test]
fn every_detached_signature_covers_the_complete_scoped_message() {
    let (statement, keys) = fixture();
    let request = Request(statement.clone());
    let message = request.signing_bytes().unwrap();
    let body = norito::encode_canonical(&statement).unwrap();
    assert_eq!(message.strip_prefix(DOMAIN), Some(body.as_slice()));
    let sign = |bytes: &[u8]| {
        keys.each_ref()
            .map(|k| Signature::new(k.private_key(), bytes))
    };
    let signatures = sign(&message);
    let check = |s: Statement, signatures: [Signature; 4]| {
        Certificate {
            statement: s,
            signatures,
        }
        .signatures()
    };
    check(statement.clone(), signatures.clone()).unwrap();
    assert!(check(statement.clone(), sign(&body)).is_err());
    for i in 0..4 {
        let mut swapped = signatures.clone();
        swapped.swap(i, (i + 1) % 4);
        assert!(check(statement.clone(), swapped).is_err());
        let mut repeat = signatures.clone();
        repeat[i] = repeat[(i + 1) % 4].clone();
        assert!(check(statement.clone(), repeat).is_err());
    }
    for n in 0..14 {
        let mut other = statement.clone();
        match n {
            0 => other.scope.genesis[0] ^= 1,
            1 => other.scope.source_block[0] ^= 1,
            2 => other.scope.source_snapshot_sha256[0] ^= 1,
            3 => other.scope.closed_journal_sha256[0] ^= 1,
            4 => other.scope.source_height += 1,
            5 => other.scope.first_height += 1,
            6 => other.scope.predecessor[0] ^= 1,
            7 => other.scope.successor[0] ^= 1,
            8 => other.scope.services[0] ^= 1,
            9 => other.scope.draft_sha256[0] ^= 1,
            10 => other.runtime_release[0] ^= 1,
            11 => other.package_sha256[0] ^= 1,
            12 => other.qualification[0] ^= 1,
            _ => other.committee.swap(1, 3),
        }
        assert!(check(other, signatures.clone()).is_err());
    }
    // A complete synthetic signature set cannot grant real deployment authority.
    let receipt = norito::encode_canonical(&Certificate {
        statement,
        signatures: signatures.clone(),
    })
    .unwrap();
    assert!(request.assemble(signatures).is_err());
    assert!(request.verify_stored(&receipt).is_err());
    assert!(request.verify_stored(&[]).is_err());
    assert!(request.verify_stored(&vec![0; LIMIT + 1]).is_err());
    assert!(
        request
            .verify_stored(&receipt[..receipt.len() - 1])
            .is_err()
    );
    let mut trailing = receipt;
    trailing.push(0);
    assert!(request.verify_stored(&trailing).is_err());
}

fn unrelated() -> ChangeSetV1 {
    ChangeSetV1 {
        network: network(TAIRA_NETWORK_ID_V1),
        root: RootScopeV1::Universal,
        predecessor: SelectionId(pin(PREDECESSOR)),
        successor: SelectionId(pin(SUCCESSOR)),
        effective_height: FIRST,
        publish: Vec::new(),
        transitions: vec![SelectionTransitionV1::SetServicesProfile(DefinitionId(
            pin(SERVICES),
        ))],
        qualification: [0; 32],
    }
}

#[test]
fn identities_alone_do_not_approve_a_draft_or_an_old_receipt() {
    let (statement, _) = fixture();
    let mut draft = unrelated();
    assert!(target(draft.network, draft.successor));
    assert!(!target(draft.network, draft.predecessor));
    assert!(!target(
        network(Hash::new(b"another genesis").into()),
        draft.successor
    ));
    assert!(Request::prepare(&draft, &statement.committee, [1; 32], [2; 32], [3; 32]).is_err());
    draft.qualification = [4; 32];
    assert!(Request::prepare(&draft, &statement.committee, [1; 32], [2; 32], [3; 32]).is_err());
    assert!(repair::verify(&[], &statement.committee).is_err());
    assert!(repair::verify(&vec![0; 61_839], &statement.committee).is_err());
    let proof = Retained {
        predecessor: draft.predecessor,
        repaired: SelectionId(pin(REPAIRED)),
        foundation: SelectionId(pin(REPAIR_PARENT)),
    };
    let profile = DefinitionId(pin(ORIGINAL_SERVICES));
    let change = ChangeSetId(pin(ORIGINAL_CHANGE));
    assert!(proof.original_trigger(change, ORIGINAL_HEIGHT, profile));
    assert!(!proof.original_trigger(change, ORIGINAL_HEIGHT + 1, profile));
    assert!(!proof.original_trigger(ChangeSetId([1; 32]), ORIGINAL_HEIGHT, profile));
    assert!(!proof.original_trigger(change, ORIGINAL_HEIGHT, DefinitionId(pin(SERVICES))));
}

#[test]
fn a_sixth_ordinary_approval_cannot_replace_a_separate_receipt() {
    let id = ChangeSetId([1; 32]);
    let mut row = ChangeSetRecordV1 {
        change_set: unrelated(),
        status: ChangeSetStatusV1::Activated(FIRST),
        proposed_ms: 1,
        approved_ms: 2,
        approved_height: LAST,
        notice: RuntimeNoticeV1 {
            blocks: 1,
            ms: 1,
            approval_cushion_ms: 1,
        },
        support_window_blocks: std::num::NonZeroU64::MIN,
        attestations: Vec::new(),
    };
    let refused =
        |row: &ChangeSetRecordV1| closed_journal(std::iter::once((&id, row)), [3; 32]).unwrap_err();
    assert!(refused(&row).contains("conflicting"));
    row.approved_height = FIRST;
    row.status = ChangeSetStatusV1::Activated(FIRST + 1);
    assert!(refused(&row).contains("conflicting"));
    row.change_set.predecessor = SelectionId([1; 32]);
    row.change_set.successor = SelectionId([2; 32]);
    row.status = ChangeSetStatusV1::Activated(LAST);
    assert!(refused(&row).contains("backdated"));
    row.status = ChangeSetStatusV1::Scheduled;
    // A later ordinary proposal is excluded from the frozen prefix. It cannot
    // stand in for any of the five missing historical rows.
    assert!(refused(&row).contains("journal changed"));
    row.approved_height = LAST;
    assert!(refused(&row).contains("unexpected"));
}
