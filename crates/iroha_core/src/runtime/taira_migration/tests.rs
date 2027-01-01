//! Negative controls for a migration proposal. Fixture keys cannot approve Taira.

use super::*;
use iroha_crypto::{Hash, HashOf, KeyPair};
use iroha_data_model::runtime::lifecycle::RuntimeNoticeV1;

fn network(genesis: [u8; 32]) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        Hash::from_marked_bytes(genesis).unwrap(),
    ))
}

fn cut() -> SourceCut {
    SourceCut {
        height: 30_000,
        block: [5; 32],
        snapshot_sha256: [6; 32],
    }
}

/// The scope of a change to `successor` right after `cut`, if this release admits it.
fn scope_of(cut: SourceCut, successor: [u8; 32], draft_sha256: [u8; 32]) -> Option<Scope> {
    let scope = Scope {
        genesis: TAIRA_NETWORK_ID_V1,
        source_height: cut.height,
        source_block: cut.block,
        source_snapshot_sha256: cut.snapshot_sha256,
        closed_journal_sha256: pin(JOURNAL),
        first_height: cut.height.checked_add(1)?,
        predecessor: pin(PREDECESSOR),
        successor,
        services: pin(SERVICES),
        draft_sha256,
    };
    scope.check().is_ok().then_some(scope)
}

fn scope() -> Scope {
    scope_of(cut(), [7; 32], [8; 32]).unwrap()
}

/// The public electorate of the original network, in the pinned finalizing order.
fn original_committee() -> [PublicKey; 4] {
    let wire = include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/1.norito");
    let proof: iroha_data_model::sumeragi_finality::SumeragiFinalityProof =
        norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
            .unwrap();
    let keys: Vec<PublicKey> = proof
        .committee
        .iter()
        .map(|member| member.public_key.clone())
        .collect();
    let mut orders = Vec::new();
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                let used = [a, b, c];
                let Some(d) = (0..4).find(|n| !used.contains(n)) else {
                    continue;
                };
                if a != b && b != c && a != c {
                    orders.push([a, b, c, d].map(|n| keys[n].clone()));
                }
            }
        }
    }
    let mut pinned = orders.into_iter().filter(|order| {
        <[u8; 32]>::from(Sha256::digest(
            norito::encode_canonical(&order.to_vec()).unwrap(),
        )) == pin(ORDER)
    });
    let order = pinned.next().expect("original finalizing order");
    assert!(pinned.next().is_none());
    order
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
    let message = statement.bytes().unwrap();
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
        signatures,
    })
    .unwrap();
    let mut trailing = receipt.clone();
    trailing.push(0);
    for (bytes, reason) in [
        (&receipt[..], "roster or evidence"),
        (&[], "length"),
        (&vec![0; LIMIT + 1], "length"),
        (&receipt[..receipt.len() - 1], ""),
        (&trailing, ""),
    ] {
        let text = Certificate::read(bytes).err().unwrap();
        assert!(text.contains(reason), "{text}");
    }
}

fn unrelated() -> ChangeSetV1 {
    ChangeSetV1 {
        network: network(TAIRA_NETWORK_ID_V1),
        root: RootScopeV1::Universal,
        predecessor: SelectionId(pin(PREDECESSOR)),
        successor: SelectionId([7; 32]),
        effective_height: cut().height + 1,
        publish: Vec::new(),
        transitions: vec![SelectionTransitionV1::SetServicesProfile(DefinitionId(
            pin(SERVICES),
        ))],
        qualification: [0; 32],
    }
}

#[test]
fn identities_alone_do_not_approve_an_old_receipt() {
    let (statement, _) = fixture();
    assert!(repair::verify(&[], &statement.committee).is_err());
    assert!(repair::verify(&vec![0; 61_839], &statement.committee).is_err());
    let proof = Retained {
        successor: SelectionId(pin(REFERENCE_SUCCESSOR)),
        predecessor: SelectionId(pin(PREDECESSOR)),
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
    let (statement, _) = fixture();
    let (last, first) = (cut().height, cut().height + 1);
    let id = ChangeSetId([1; 32]);
    let mut row = ChangeSetRecordV1 {
        change_set: unrelated(),
        status: ChangeSetStatusV1::Activated(first),
        proposed_ms: 1,
        approved_ms: 2,
        approved_height: last,
        notice: RuntimeNoticeV1 {
            blocks: 1,
            ms: 1,
            approval_cushion_ms: 1,
        },
        support_window_blocks: std::num::NonZeroU64::MIN,
        attestations: Vec::new(),
    };
    let refused = |row: &ChangeSetRecordV1| {
        closed_journal(std::iter::once((&id, row)), &statement).unwrap_err()
    };
    assert!(refused(&row).contains("conflicting"));
    row.approved_height = first;
    row.status = ChangeSetStatusV1::Activated(first + 1);
    assert!(refused(&row).contains("conflicting"));
    row.change_set.predecessor = SelectionId([1; 32]);
    row.change_set.successor = SelectionId([2; 32]);
    row.status = ChangeSetStatusV1::Activated(last);
    assert!(refused(&row).contains("backdated"));
    row.status = ChangeSetStatusV1::Scheduled;
    // A later ordinary proposal is excluded from the frozen prefix. It cannot
    // stand in for any of the five missing historical rows.
    assert!(refused(&row).contains("journal changed"));
    row.approved_height = last;
    assert!(refused(&row).contains("unexpected"));
}

#[test]
fn a_signed_cut_is_free_only_where_the_release_cannot_know_it() {
    let committee = original_committee();
    let statement = |scope: Scope| Statement {
        scope,
        committee: committee.clone(),
        runtime_release: [1; 32],
        package_sha256: [2; 32],
        qualification: [3; 32],
    };
    let valid = statement(scope());
    valid.check().unwrap();
    assert_eq!(valid.scope.cut(), cut());
    let edits: &[fn(&mut Scope)] = &[
        |s| s.genesis[0] ^= 1,
        |s| s.closed_journal_sha256[0] ^= 1,
        |s| s.predecessor[0] ^= 1,
        |s| s.services[0] ^= 1,
        |s| s.first_height += 1,
        |s| s.first_height -= 1,
        |s| s.source_height += 1,
        |s| s.source_block = [0; 32],
        |s| s.source_block = s.genesis,
        |s| s.source_snapshot_sha256 = [0; 32],
        |s| s.successor = [0; 32],
        |s| s.successor = s.predecessor,
        |s| s.draft_sha256 = [0; 32],
        // The reviewed reference successor belongs to one height only.
        |s| s.successor = pin(REFERENCE_SUCCESSOR),
        |s| s.draft_sha256 = pin(REFERENCE_DRAFT),
        |s| (s.source_height, s.first_height) = (REFERENCE_HEIGHT - 1, REFERENCE_HEIGHT),
        |s| (s.source_height, s.first_height) = (EARLIEST - 1, EARLIEST),
        |s| (s.source_height, s.first_height) = (u64::MAX, 0),
    ];
    for edit in edits {
        let mut changed = scope();
        edit(&mut changed);
        assert!(statement(changed).check().is_err());
    }
    let reference = SourceCut {
        height: EARLIEST,
        ..cut()
    };
    assert!(scope_of(reference, [7; 32], [8; 32]).is_none());
    assert!(scope_of(reference, pin(REFERENCE_SUCCESSOR), pin(REFERENCE_DRAFT)).is_some());
    let overflow = SourceCut {
        height: u64::MAX,
        ..cut()
    };
    assert!(scope_of(overflow, [7; 32], [8; 32]).is_none());
    let mut reordered = valid.clone();
    reordered.committee.swap(0, 1);
    assert!(reordered.check().is_err());
    let edits: &[fn(&mut Statement)] = &[
        |s| s.runtime_release = [0; 32],
        |s| s.package_sha256 = [0; 32],
        |s| s.qualification = [0; 32],
    ];
    for edit in edits {
        let mut changed = valid.clone();
        edit(&mut changed);
        assert!(changed.check().is_err());
    }
}

/// The State at the source height is the first one that carries the receipt.
///
/// The reader enters `explain` after the four real signatures. A World without the closed
/// journal is refused there too, but only by the check that follows the height rule. So the
/// refusal shows which of the two rules a height meets.
#[test]
fn the_receipt_is_admitted_from_the_source_height_on() {
    use crate::state::World;
    let catalog = crate::runtime::release_catalog().unwrap();
    let (statement, keys) = fixture();
    let world = World::new();
    let refusal = |genesis, height| {
        explain(&statement, &world.view(), network(genesis), height, catalog)
            .err()
            .unwrap()
    };
    let source = statement.scope.source_height;
    assert_eq!(statement.scope.first_height, source + 1);
    for height in [source, source + 1, u64::MAX] {
        let text = refusal(TAIRA_NETWORK_ID_V1, height);
        assert!(text.contains("journal changed"), "{height}: {text}");
    }
    let mut foreign = TAIRA_NETWORK_ID_V1;
    foreign[0] ^= 1;
    for (genesis, height) in [
        (TAIRA_NETWORK_ID_V1, source - 1),
        (TAIRA_NETWORK_ID_V1, 0),
        (foreign, source),
        (foreign, source + 1),
    ] {
        let text = refusal(genesis, height);
        assert!(text.contains("foreign or premature"), "{height}: {text}");
    }
    // The reader itself: no receipt explains nothing, and one without the four signatures of
    // the original validators is refused at every height.
    let taira = network(TAIRA_NETWORK_ID_V1);
    assert!(matches!(
        read(&world.view(), taira, source, catalog),
        Ok(None)
    ));
    let message = statement.bytes().unwrap();
    let synthetic = Certificate {
        signatures: keys
            .each_ref()
            .map(|key| Signature::new(key.private_key(), &message)),
        statement,
    };
    let raw = norito::encode_canonical(&synthetic).unwrap();
    let mut world = World::new();
    let path: StatePath = CERTIFICATE_PATH.parse().unwrap();
    *world.smart_contract_state_mut_for_testing() = [(path, raw)].into_iter().collect();
    for height in [source - 1, source, source + 1] {
        let text = read(&world.view(), taira, height, catalog).err().unwrap();
        assert!(text.contains("roster or evidence"), "{height}: {text}");
    }
}

#[test]
fn the_scope_admits_taira_from_the_source_height_on() {
    let scope = scope();
    let taira = network(TAIRA_NETWORK_ID_V1);
    assert_eq!(scope.first_height, scope.source_height + 1);
    assert!(scope.admits(taira, scope.source_height));
    assert!(scope.admits(taira, scope.first_height));
    assert!(scope.admits(taira, u64::MAX));
    assert!(!scope.admits(taira, scope.source_height - 1));
    assert!(!scope.admits(taira, 0));
    let mut foreign = TAIRA_NETWORK_ID_V1;
    foreign[0] ^= 1;
    assert!(!scope.admits(network(foreign), scope.source_height));
}

#[test]
fn a_restored_receipt_needs_the_archive_it_names() {
    use crate::state::World;
    let kura = Kura::blank_kura_for_testing();
    let mut world = World::new();
    verify_restored(&world.view(), &kura).unwrap();
    let (statement, keys) = fixture();
    let message = statement.bytes().unwrap();
    let synthetic = norito::encode_canonical(&Certificate {
        signatures: keys
            .each_ref()
            .map(|key| Signature::new(key.private_key(), &message)),
        statement,
    })
    .unwrap();
    let path: StatePath = CERTIFICATE_PATH.parse().unwrap();
    for raw in [vec![0], synthetic] {
        *world.smart_contract_state_mut_for_testing() = [(path.clone(), raw)].into_iter().collect();
        assert!(verify_restored(&world.view(), &kura).is_err());
    }
    assert!(kura.verify_taira_runtime_source(&cut()).is_err());
}

/// Both compiled profiles retain the same trigger lifecycle. Only the reviewed successor
/// adds the SORA Parliament result service and qualifies for the migration receipt.
#[test]
fn migration_receipt_rejects_the_compiled_predecessor_profile() {
    use iroha_data_model::governance::anonymous_ballot::{
        RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1, RUNTIME_ENACTMENT_RESULT_SERVICE_V1,
    };

    let catalog = crate::runtime::release_catalog().unwrap();
    assert_eq!(catalog.unsupported(&catalog.baseline), None);
    let original = DefinitionId(pin(ORIGINAL_SERVICES));
    let reviewed = DefinitionId(pin(SERVICES));
    let trigger = Hash::new(TRIGGER_LIFECYCLE_SERVICE_CLOSURE).into();
    let result = Hash::new(RUNTIME_ENACTMENT_RESULT_SERVICE_CLOSURE_V1).into();
    for (profile, has_result) in [(original, false), (reviewed, true)] {
        assert!(catalog.executes_definition(&profile));
        assert!(
            catalog
                .service_enabled(profile, "trigger_lifecycle", trigger)
                .unwrap()
        );
        assert_eq!(
            catalog
                .service_enabled(profile, RUNTIME_ENACTMENT_RESULT_SERVICE_V1, result)
                .unwrap(),
            has_result,
        );
    }

    let mut receipt_scope = scope();
    assert_eq!(receipt_scope.services, reviewed.0);
    receipt_scope.check().unwrap();
    receipt_scope.services = original.0;
    assert_eq!(
        receipt_scope.check().unwrap_err(),
        "unreviewed Taira migration scope"
    );
}

/// Identify unsupported definitions in the complete captured selection. A compiled
/// services profile alone says nothing about support for its historical bindings.
///
/// - `TAIRA_REAL_SELECTION`: `world.runtime_selection` of a captured State, as JSON text.
#[test]
#[ignore = "needs a captured runtime selection"]
fn the_captured_selection_is_not_executable_as_it_stands() {
    use iroha_data_model::runtime::definition::RootSelectionV1;
    let path = std::env::var("TAIRA_REAL_SELECTION").expect("set TAIRA_REAL_SELECTION");
    let cell: norito::json::Value =
        norito::json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let selection: RootSelectionV1 =
        norito::json::from_value(cell.get("blocks").unwrap().clone()).unwrap();
    assert_eq!(selection.services_profile.0, pin(ORIGINAL_SERVICES));
    let catalog = crate::runtime::release_catalog().unwrap();
    let missing: Vec<_> = [
        selection.kernel,
        selection.commitment_profile,
        selection.services_profile,
    ]
    .into_iter()
    .chain(selection.installed_storage.iter().copied())
    .chain(selection.active.iter().copied())
    .filter(|id| !catalog.executes_definition(id))
    .collect();
    eprintln!("the release cannot execute {}: {missing:?}", missing.len());
    assert_eq!(catalog.unsupported(&selection), missing.first().copied());
    assert!(
        !missing.is_empty(),
        "the complete captured selection must be refused"
    );
    assert!(!missing.contains(&selection.services_profile));
}
