//! Paging, and rows that no citizen writes. The signed routes run in
//! `tests/lib_runtime_handlers/governance_account_reads_http.rs`.

use iroha_core::{
    governance::parliament::inviting_parliament_attempt_for_testing,
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::isi::citizen_referendum::PlainBallotAdvice,
    state::{ElectionState, GovernanceProposalRecord, GovernanceProposalStatus, World},
};
use iroha_data_model::{
    block::BlockHeader,
    escrow::AssetEscrowResolution,
    governance::{
        conviction::{PlainVotingContextV1, PlainVotingResultV1},
        types::{AbiVersion, ContractAbiHash, ContractCodeHash, DeployContractProposal},
    },
    smart_contract::ContractAddress,
};
use iroha_model_base::topology::DataSpaceId;
use iroha_primitives::{nonzero, numeric::Quantity};
use iroha_test_samples::{ALICE_ID, BOB_ID, CARPENTER_ID};

use super::*;

fn page(cursor: Option<&str>, limit: Option<&str>) -> PageQueryV1 {
    PageQueryV1 {
        cursor: cursor.map(str::to_owned),
        limit: limit.map(str::to_owned),
    }
}

fn code(error: Error) -> &'static str {
    let Error::AppQueryValidation { code, .. } = error else {
        panic!("expected a refused query, got {error:?}");
    };
    code
}

/// A state with one finalized confidential referendum per ID.
fn state_with(ids: &[&str]) -> State {
    let state = State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let mut tx = block.transaction();
    for id in ids {
        tx.world.governance_referenda_mut().insert(
            (*id).to_owned(),
            GovernanceReferendumRecord {
                h_start: 1,
                h_end: 10,
                status: GovernanceReferendumStatus::Closed,
                mode: GovernanceReferendumMode::Zk,
                plain_context: PlainVotingContextV1::NotApplicable,
                plain_result: PlainVotingResultV1::NotApplicable,
            },
        );
        tx.world.elections_mut().insert(
            (*id).to_owned(),
            ElectionState {
                finalized: true,
                tally: vec![7, 3, 5],
                ..ElectionState::default()
            },
        );
    }
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("commit the referenda");
    state
}

/// A Parliament proposal with content of its own for each `seed`.
fn deployment(state: &State, proposer: &AccountId, seed: u8) -> ProposalKind {
    ProposalKind::DeployContract(DeployContractProposal {
        proposal_operator: proposer.clone(),
        contract_address: ContractAddress::derive(
            state.network_id_ref(),
            proposer,
            seed.into(),
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address"),
        code_hash: ContractCodeHash::new([seed; 32]),
        abi_hash: ContractAbiHash::new([0x22; 32]),
        abi_version: AbiVersion::new(1),
        manifest_provenance: None,
    })
}

/// An escrow from Alice to Bob, with a term of each optional kind.
fn escrow_record(kind: AssetEscrowKind, status: AssetEscrowStatus) -> AssetEscrowRecord {
    AssetEscrowRecord {
        id: EscrowId::new(Hash::new("bicycle")),
        seller: ALICE_ID.clone(),
        buyer: Some(BOB_ID.clone()),
        asset_definition: "6TEAJqbb8oEPmLncoNiMRbLEK6tw".parse().expect("asset"),
        amount: Quantity::from(100_u64),
        custody: ALICE_ID.clone(),
        status,
        kind,
        remaining_amount: Quantity::from(70_u64),
        release_authority: Some(CARPENTER_ID.clone()),
        expires_at_ms: Some(9),
        evidence_hashes: vec![Hash::new("offer")],
        conditions: Vec::new(),
        created_at_ms: 1,
        accepted_at_ms: None,
        payment_sent_at_ms: None,
        disputed_at_ms: None,
        closed_at_ms: None,
        resolution: None,
    }
}

#[test]
fn a_refused_query_keeps_its_code_and_reason() {
    match bad_request("invalid_limit", "limit is too high") {
        Error::AppQueryValidation { code, message } => {
            assert_eq!(
                (code, message.as_str()),
                ("invalid_limit", "limit is too high")
            );
        }
        other => panic!("expected a refused query, got {other:?}"),
    }
}

#[test]
fn the_clock_and_the_next_block_follow_the_committed_height() {
    let state = state_with(&[]);
    let mut snapshot = Snapshot::of(&state).expect("snapshot");
    assert_eq!(snapshot.next_height(), snapshot.height + 1);
    let clock = snapshot.clock(&state).expect("clock");
    assert_eq!(clock.current_height, snapshot.height.to_string());
    // No block was committed, so there is no time yet.
    assert_eq!(
        (snapshot.height, clock.current_block_timestamp_ms.as_str()),
        (0, "0")
    );
    let cadence = snapshot
        .view
        .world()
        .parameters()
        .sumeragi()
        .block_cadence_ms;
    assert_eq!(clock.target_block_time_ms, cadence.to_string());

    snapshot.height = 41;
    assert_eq!(snapshot.next_height(), 42);
    assert_eq!(snapshot.clock(&state).expect("clock").current_height, "41");
    snapshot.height = u64::MAX;
    assert_eq!(snapshot.next_height(), u64::MAX);
}

#[test]
fn a_limit_is_a_canonical_number_from_1_to_50() {
    assert_eq!(page_limit(None).expect("default"), DEFAULT_LIMIT);
    assert_eq!(page_limit(Some("1")).expect("least"), 1);
    assert_eq!(page_limit(Some("50")).expect("most"), MAX_LIMIT);
    for text in [
        "0",
        "51",
        "",
        "05",
        "+5",
        " 5",
        "5.0",
        "-1",
        "x",
        "99999999999999999999",
    ] {
        assert_eq!(code(page_limit(Some(text)).unwrap_err()), "invalid_limit");
    }
}

#[test]
fn a_cursor_continues_only_the_list_that_issued_it() {
    let scopes = [
        CursorScope::Referenda,
        CursorScope::Attempts,
        CursorScope::Escrows,
        CursorScope::DisputedEscrows,
        CursorScope::ResolvedEscrows,
    ];
    for issued in scopes {
        let cursor = issued.encode(b"park");
        for read in scopes {
            let decoded = read.decode(Some(&cursor), referendum_key);
            if issued == read {
                assert_eq!(decoded.expect("own cursor"), Some("park".to_owned()));
            } else {
                assert_eq!(code(decoded.unwrap_err()), "invalid_cursor");
            }
        }
    }
    let scope = CursorScope::Referenda;
    let longest = "r".repeat(128);
    assert_eq!(
        scope
            .decode(Some(&scope.encode(longest.as_bytes())), referendum_key)
            .expect("the longest ID"),
        Some(longest)
    );
    let upper = scope.encode(b"park").to_uppercase();
    let too_long = scope.encode("r".repeat(129).as_bytes());
    let not_an_id = scope.encode(b".hidden");
    for text in [
        "",
        "0",
        "zz",
        &upper,
        &too_long,
        &not_an_id,
        &scope.encode(b""),
    ] {
        let refused = scope.decode(Some(text), referendum_key).unwrap_err();
        assert_eq!(code(refused), "invalid_cursor", "{text}");
    }
    assert_eq!(
        scope.decode(None, referendum_key).expect("first page"),
        None
    );
}

#[test]
fn a_referendum_cursor_holds_one_valid_id() {
    let id = "park-lights.2026";
    assert_eq!(referendum_key(id.as_bytes()), Some(id.to_owned()));
    let longest = "r".repeat(128);
    assert_eq!(referendum_key(longest.as_bytes()), Some(longest));
    let too_long = "r".repeat(129);
    for bytes in [b"".as_slice(), b".hidden", b"\xff", too_long.as_bytes()] {
        assert_eq!(referendum_key(bytes), None);
    }
}

#[test]
fn an_escrow_cursor_holds_one_canonical_hash() {
    let id = Hash::new("bicycle");
    assert_eq!(escrow_key(id.as_ref()), Some(EscrowId::new(id)));
    assert_eq!(escrow_key(&id.as_ref()[1..]), None);
    let mut unmarked = *id.as_ref();
    unmarked[Hash::LENGTH - 1] &= 0xFE;
    assert_eq!(escrow_key(&unmarked), None);
}

#[test]
fn the_referenda_are_paged_in_id_order_without_gaps_or_repeats() {
    let state = state_with(&["c", "a", "e", "b", "d"]);
    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let JsonBody(answer) =
            referenda(&state, &ALICE_ID, &page(cursor.as_deref(), Some("2"))).expect("page");
        assert!(answer.referenda.len() <= 2);
        seen.extend(answer.referenda.into_iter().map(|row| row.referendum_id));
        cursor = answer.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen, ["a", "b", "c", "d", "e"]);
}

#[test]
fn a_confidential_referendum_has_its_tally_and_no_public_ballot() {
    let state = state_with(&["zk"]);
    let JsonBody(answer) = referenda(&state, &ALICE_ID, &page(None, None)).expect("page");
    let [row] = answer.referenda.as_slice() else {
        panic!("one referendum");
    };
    assert_eq!(
        (row.mode, row.origin, row.status),
        ("ZK", "STANDALONE", "CLOSED")
    );
    let tally = &row.tally;
    assert_eq!(
        [
            &tally.approve,
            &tally.reject,
            &tally.abstain,
            &tally.ballots
        ],
        ["7", "3", "5", "0"]
    );
    assert!(row.policy.is_none() && row.ballot.is_none() && row.own_ballot.is_none());
    assert!(row.decision.is_none() && row.proposal.is_none());
    // The baseline root does not select the addition.
    assert_eq!(answer.creation.refusal, Some("FEATURE_NOT_ACTIVE"));
    assert!(!answer.creation.available);
}

#[test]
fn a_tally_needs_a_finalized_election_or_a_frozen_policy() {
    let state = state_with(&["zk"]);
    let view = state.query_view();
    let world = view.world();
    let [counted, unknown] = ["zk", "other"].map(str::to_owned);
    let record = world
        .governance_referenda()
        .get(&counted)
        .expect("referendum")
        .clone();
    let weights =
        |id: &String, record: &GovernanceReferendumRecord| referendum_weights(world, id, record, 9);
    assert_eq!(weights(&counted, &record).expect("tally"), [7, 3, 5]);
    assert_eq!(weights(&unknown, &record).expect("no tally yet"), [0; 3]);
    let public = GovernanceReferendumRecord {
        mode: GovernanceReferendumMode::Plain,
        ..record
    };
    assert!(weights(&counted, &public).is_err(), "it froze no policy");
}

#[test]
fn an_account_without_rows_gets_empty_answers_and_named_refusals() {
    let state = state_with(&[]);
    let JsonBody(release) = citizenship_release(&state, &ALICE_ID).expect("release");
    assert_eq!(release.account_id, ALICE_ID.to_string());
    assert_eq!((release.is_citizen, release.releasable), (false, false));
    assert_eq!(release.bonded_amount, None);
    assert!(release.blockers.is_empty() && !release.blockers_truncated);

    let JsonBody(own) = escrows(&state, &ALICE_ID, &page(None, None)).expect("own escrows");
    assert!(own.escrows.is_empty() && own.next_cursor.is_none());
    let docket_cursor = CursorScope::DisputedEscrows.encode(Hash::new("bicycle").as_ref());
    for (query, refusal) in [
        (page(None, Some("0")), "invalid_limit"),
        (page(Some(&docket_cursor), None), "invalid_cursor"),
    ] {
        assert_eq!(
            code(escrows(&state, &ALICE_ID, &query).unwrap_err()),
            refusal
        );
    }

    let refused = escrow(&state, &ALICE_ID, "bicycle").unwrap_err();
    assert_eq!(code(refused), "invalid_escrow_id");
    let unknown = Hash::new("bicycle").to_string();
    assert!(matches!(
        escrow(&state, &ALICE_ID, &unknown),
        Err(Error::AppNotFound {
            code: "escrow_not_found",
            ..
        })
    ));

    let docket = |status: Option<&str>| {
        let query = DocketQueryV1 {
            status: status.map(str::to_owned),
            ..DocketQueryV1::default()
        };
        court_disputes(&state, &ALICE_ID, &query)
    };
    assert_eq!(code(docket(Some("OPEN")).unwrap_err()), "invalid_status");
    for status in [None, Some("DISPUTED"), Some("RESOLVED")] {
        assert!(matches!(
            docket(status),
            Err(Error::AppForbidden {
                code: "court_permission_required",
                ..
            })
        ));
    }
}

#[test]
fn ballot_advice_names_one_action_or_one_refusal() {
    use PlainBallotRefusal as Refusal;

    let advice = |refusal, at_capacity, update| {
        ballot_advice(PlainBallotAdvice {
            refusal,
            at_capacity,
            update,
            minimum_amount: Quantity::from(150_u64),
            minimum_duration_blocks: 3_600,
        })
    };
    for (update, action) in [
        (false, "CAST_PLAIN_BALLOT"),
        (true, "UPDATE_PLAIN_CONVICTION"),
    ] {
        let row = advice(None, false, update);
        assert_eq!((row.action, row.refusal), (Some(action), None));
        assert_eq!(row.minimum_amount, "150");
        assert_eq!(row.minimum_duration_blocks, "3600");
        for (refusal, code) in [
            (Refusal::PlainVotingDisabled, "PLAIN_VOTING_DISABLED"),
            (Refusal::NotOpenYet, "NOT_OPEN_YET"),
            (Refusal::Closed, "CLOSED"),
            (Refusal::CitizenshipRequired, "CITIZENSHIP_REQUIRED"),
            (Refusal::PermissionRequired, "BALLOT_PERMISSION_REQUIRED"),
            (Refusal::Slashed, "BALLOT_SLASHED"),
        ] {
            for at_capacity in [false, true] {
                let row = advice(Some(refusal), at_capacity, update);
                assert_eq!((row.action, row.refusal), (None, Some(code)));
            }
        }
        // A full ledger offers no action either.
        let row = advice(None, true, update);
        assert_eq!(
            (row.action, row.refusal),
            (None, Some("BALLOT_CAPACITY_REACHED"))
        );
    }
}

#[test]
fn a_member_action_names_exactly_the_ids_of_its_transition() {
    use ParliamentMemberActionKindV1 as Kind;

    let election_attempt_id = BodyElectionAttemptId::new([1; 32]);
    let body_instance_id = BodyInstanceId::new([2; 32]);
    let assignment_id = AssignmentId::new([3; 32]);
    let ballot_attempt_id = BallotAttemptId::new([4; 32]);
    for (kind, name, ids) in [
        (
            Kind::RecordInvitationResponse {
                election_attempt_id,
            },
            "RECORD_INVITATION_RESPONSE",
            ["01", "", "", ""],
        ),
        (
            Kind::RecordAttemptAbsence {
                body_instance_id,
                assignment_id,
            },
            "RECORD_ATTEMPT_ABSENCE",
            ["", "02", "03", ""],
        ),
        (
            Kind::EndorsePublicFinding { body_instance_id },
            "ENDORSE_PUBLIC_FINDING",
            ["", "02", "", ""],
        ),
        (
            Kind::RegisterBallotParticipant { ballot_attempt_id },
            "REGISTER_BALLOT_PARTICIPANT",
            ["", "", "", "04"],
        ),
        (
            Kind::RecordBallotDropout { ballot_attempt_id },
            "RECORD_BALLOT_DROPOUT",
            ["", "", "", "04"],
        ),
    ] {
        for (deadline_height, text) in [(None, None), (Some(4_900), Some("4900"))] {
            let row = member_action(ParliamentMemberActionV1 {
                body: ParliamentBody::PolicyJury,
                kind,
                deadline_height,
            });
            let row = norito::json::to_value(&row).expect("row");
            assert_eq!(row["kind"].as_str(), Some(name));
            assert_eq!(row["body"].as_str(), Some("policy-jury"));
            assert_eq!(row["deadline_height"].as_str(), text, "{name}");
            assert_eq!(row["deadline_height"].is_null(), text.is_none(), "{name}");
            for (field, byte) in [
                "election_attempt_id",
                "body_instance_id",
                "assignment_id",
                "ballot_attempt_id",
            ]
            .into_iter()
            .zip(ids)
            {
                if byte.is_empty() {
                    assert!(row[field].is_null(), "{name}: {field}");
                } else {
                    assert_eq!(
                        row[field].as_str(),
                        Some(byte.repeat(32).as_str()),
                        "{name}: {field}"
                    );
                }
            }
        }
    }
}

#[test]
fn seats_and_invitations_use_the_published_names() {
    let seat = |absent, endorsed_result_root| {
        let row = own_seat(ParliamentMemberSeatV1 {
            body: ParliamentBody::RulesCommittee,
            body_instance_id: BodyInstanceId::new([2; 32]),
            assignment_id: AssignmentId::new([3; 32]),
            absent,
            endorsed_result_root,
        });
        norito::json::to_value(&row).expect("seat")
    };
    let row = seat(false, Some([0xab; 32]));
    assert_eq!(row["body"].as_str(), Some("rules-committee"));
    assert_eq!(row["absent"].as_bool(), Some(false));
    assert_eq!(
        row["endorsed_result_root"].as_str(),
        Some("ab".repeat(32).as_str())
    );
    let row = seat(true, None);
    assert_eq!(row["absent"].as_bool(), Some(true));
    assert!(row["endorsed_result_root"].is_null());

    for (alternate, rank) in [(false, "PRIMARY"), (true, "ALTERNATE")] {
        for (accepted, response) in [
            (None, None),
            (Some(true), Some("ACCEPTED")),
            (Some(false), Some("DECLINED")),
        ] {
            for (close_height, text) in [(None, None), (Some(1_300), Some("1300".to_owned()))] {
                let row = own_invitation(ParliamentMemberInvitationV1 {
                    body: ParliamentBody::AgendaCouncil,
                    election_attempt_id: BodyElectionAttemptId::new([1; 32]),
                    alternate,
                    accepted,
                    close_height,
                });
                assert_eq!((row.rank, row.response), (rank, response));
                assert_eq!(row.close_height, text);
            }
        }
    }
}

/// The names that the published schema admits for one field of one row.
fn published_names(schema: &str, field: &str) -> Vec<String> {
    let document = crate::openapi::compiled_spec();
    let declared = &document["components"]["schemas"][schema]["properties"][field];
    let list = declared["enum"].as_array().unwrap_or_else(|| {
        // A field that can be null names its values in the first alternative.
        declared["anyOf"][0]["enum"]
            .as_array()
            .unwrap_or_else(|| panic!("{schema}.{field} lists no names: {declared:?}"))
    });
    list.iter()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect()
}

#[test]
fn parliament_progress_uses_the_published_names_in_pipeline_order() {
    use BodyInstanceStatusV1 as Status;
    use DeliberationPhaseV1 as Phase;
    use GovernanceStageV1 as Stage;

    let stages = [
        Stage::Qualification,
        Stage::Rules,
        Stage::Agenda,
        Stage::Interest,
        Stage::Review,
        Stage::Coordination,
        Stage::Mpc,
        Stage::Fma,
        Stage::Oversight,
        Stage::PolicyJury,
        Stage::ConfirmationJury,
        Stage::Certification,
        Stage::Enactment,
    ]
    .map(stage);
    let row = "GovernanceParliamentAttemptRowV1";
    assert_eq!(stages.as_slice(), published_names(row, "stage"));

    let statuses = [
        Status::AwaitingSortition,
        Status::AcceptingInvitations,
        Status::RosterSealed,
        Status::Deliberating(Phase::Vote),
        Status::Balloting,
        Status::Approved,
        Status::Rejected,
        Status::NoQuorum,
        Status::NoResult,
        Status::Superseded,
    ]
    .map(body_status);
    let row = "GovernanceParliamentBodyRowV1";
    assert_eq!(
        statuses.map(|(name, _)| name).as_slice(),
        published_names(row, "body_status")
    );
    for (name, phase) in statuses {
        assert_eq!(phase.is_some(), name == "DELIBERATING", "{name}");
    }
    let phases = [
        Phase::Orientation,
        Phase::Evidence,
        Phase::Questions,
        Phase::Responses,
        Phase::Deliberation,
        Phase::Reflection,
        Phase::Vote,
    ]
    .map(|phase| {
        let (name, phase) = body_status(Status::Deliberating(phase));
        assert_eq!(name, "DELIBERATING");
        phase.expect("a phase")
    });
    assert_eq!(
        phases.as_slice(),
        published_names(row, "deliberation_phase")
    );
}

#[test]
fn only_marketplace_escrows_offer_actions() {
    use AssetEscrowKind as Kind;
    use AssetEscrowStatus as Status;

    let state = state_with(&[]);
    let view = state.query_view();
    let world = view.world();
    let everything = published_names("GovernanceAssetEscrowRowV1", "status");
    let mut seen = Vec::new();
    for status in [
        Status::Open,
        Status::Accepted,
        Status::PaymentSent,
        Status::Disputed,
        Status::Released,
        Status::Cancelled,
        Status::Resolved,
        Status::Locked,
        Status::DrawnDown,
        Status::Expired,
    ] {
        for (kind, name) in [
            (Kind::Marketplace, "MARKETPLACE"),
            (Kind::Lock, "LOCK"),
            (Kind::Conditional, "CONDITIONAL"),
        ] {
            let record = escrow_record(kind, status);
            let actions = |caller: &AccountId, court| {
                let row = escrow_row(world, &record, caller, court);
                assert_eq!(row.kind, name);
                row.actions
            };
            let [seller, buyer, court, stranger] = [
                (&*ALICE_ID, false),
                (&*BOB_ID, false),
                (&*CARPENTER_ID, true),
                (&*CARPENTER_ID, false),
            ]
            .map(|(caller, court)| actions(caller, court));
            if kind != Kind::Marketplace {
                assert!(
                    [seller, buyer, court, stranger].concat().is_empty(),
                    "{name}"
                );
                continue;
            }
            let expected: [&[&str]; 4] = match status {
                Status::Open => [
                    &["CANCEL_ASSET_ESCROW"],
                    &["ACCEPT_ASSET_ESCROW"],
                    &["ACCEPT_ASSET_ESCROW"],
                    &["ACCEPT_ASSET_ESCROW"],
                ],
                Status::Accepted => [
                    &["CANCEL_ASSET_ESCROW", "OPEN_ESCROW_DISPUTE"],
                    &["MARK_ESCROW_PAYMENT_SENT", "OPEN_ESCROW_DISPUTE"],
                    &[],
                    &[],
                ],
                Status::PaymentSent => [
                    &["RELEASE_ASSET_ESCROW", "OPEN_ESCROW_DISPUTE"],
                    &["OPEN_ESCROW_DISPUTE"],
                    &[],
                    &[],
                ],
                Status::Disputed => [&[], &[], &["RESOLVE_ESCROW_DISPUTE"], &[]],
                _ => [&[], &[], &[], &[]],
            };
            let listed = [seller, buyer, court, stranger].map(|mut actions| {
                actions.sort_unstable();
                actions
            });
            let expected = expected.map(|actions| {
                let mut actions = actions.to_vec();
                actions.sort_unstable();
                actions
            });
            assert_eq!(listed, expected, "{status:?}");
        }
        let lock = escrow_record(Kind::Lock, status);
        let row = escrow_row(world, &lock, &CARPENTER_ID, false);
        assert_eq!(row.caller_role, None);
        assert_eq!(row.release_authority, Some(CARPENTER_ID.to_string()));
        assert_eq!(row.expires_at_ms.as_deref(), Some("9"));
        assert_eq!(
            (row.amount.as_str(), row.remaining_amount.as_str()),
            ("100", "70")
        );
        seen.push(row.status.to_owned());
    }
    assert_eq!(seen, everything);

    let mut settled = escrow_record(Kind::Marketplace, Status::Resolved);
    settled.resolution = Some(AssetEscrowResolution {
        resolver: CARPENTER_ID.clone(),
        buyer_amount: Quantity::from(60_u64),
        seller_amount: Quantity::from(40_u64),
        evidence_hashes: vec![Hash::new("judgment")],
        resolved_at_ms: 7,
    });
    let row = escrow_row(world, &settled, &BOB_ID, false);
    assert_eq!(row.caller_role, Some("BUYER"));
    let resolution = row.resolution.expect("the decision");
    assert_eq!(resolution.resolver, CARPENTER_ID.to_string());
    assert_eq!(
        [
            resolution.buyer_amount.as_str(),
            &resolution.seller_amount,
            &resolution.resolved_at_ms
        ],
        ["60", "40", "7"]
    );
    assert_eq!(resolution.evidence_hashes, [Hash::new("judgment")]);
}

#[test]
fn escrow_rows_keep_their_order_and_give_a_cursor_only_when_a_row_follows() {
    let state = state_with(&[]);
    let view = state.query_view();
    let first = escrow_record(AssetEscrowKind::Marketplace, AssetEscrowStatus::Open);
    let mut last = first.clone();
    last.id = EscrowId::new(Hash::new("piano"));
    let scope = CursorScope::Escrows;
    for has_more in [false, true] {
        let page = AssetEscrowPageV1 {
            records: vec![&first, &last],
            has_more,
        };
        let (rows, cursor) = escrow_rows(view.world(), &page, scope, &ALICE_ID);
        let ids = rows.iter().map(|row| row.escrow_id).collect::<Vec<_>>();
        assert_eq!(ids, [*first.id.as_hash(), *last.id.as_hash()]);
        assert!(rows.iter().all(|row| row.caller_role == Some("SELLER")));
        let next = scope.decode(cursor.as_deref(), escrow_key);
        assert_eq!(next.expect("own cursor"), has_more.then_some(last.id));
    }
}

#[test]
fn an_attempt_row_names_its_proposal_and_what_the_caller_may_do() {
    let state = state_with(&[]);
    let proposal = deployment(&state, &BOB_ID, 1);
    let attempt = inviting_parliament_attempt_for_testing(
        &proposal,
        [&*ALICE_ID, &*BOB_ID, &*CARPENTER_ID]
            .map(Clone::clone)
            .to_vec(),
        state.network_id_ref(),
        2,
        20,
    );
    {
        let view = state.query_view();
        let refused = attempt_row(view.world(), &attempt, &ALICE_ID, 3);
        assert!(matches!(
            refused,
            Err(Error::Query(ValidationFail::InternalError(_)))
        ));
    }

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let mut tx = block.transaction();
    tx.world.governance_proposals_mut().insert(
        proposal.fingerprint(),
        GovernanceProposalRecord {
            proposer: BOB_ID.clone(),
            kind: proposal,
            created_height: 1,
            status: GovernanceProposalStatus::Proposed,
        },
    );
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("commit the proposal");
    let view = state.query_view();
    let row = |height| attempt_row(view.world(), &attempt, &ALICE_ID, height).expect("row");
    let open = row(3);
    assert_eq!(open.governance_attempt_id, attempt.attempt().id);
    assert_eq!(open.proposal_content_id, attempt.proposal_content_id());
    assert_eq!(
        (open.proposal_kind, open.proposer),
        ("DEPLOY_CONTRACT", BOB_ID.to_string())
    );
    assert_eq!((open.status, open.terminal_height), ("ACTIVE", None));
    let kinds = open.actions.iter().map(|action| action.kind);
    assert!(kinds.eq(["RECORD_INVITATION_RESPONSE"]));
    // The invitations are open for 20 blocks from height 2.
    assert!(row(100).actions.is_empty());
}

#[test]
fn attempts_page_in_id_order_and_their_proposals_are_not_referenda() {
    let state = state_with(&["park"]);
    let proposals = [1_u8, 2, 3].map(|seed| deployment(&state, &ALICE_ID, seed));
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
    let mut tx = block.transaction();
    let mut ids = Vec::new();
    for proposal in &proposals {
        let attempt = inviting_parliament_attempt_for_testing(
            proposal,
            [&*ALICE_ID, &*BOB_ID, &*CARPENTER_ID]
                .map(Clone::clone)
                .to_vec(),
            state.network_id_ref(),
            2,
            20,
        );
        let fingerprint = proposal.fingerprint();
        tx.world.governance_proposals_mut().insert(
            fingerprint,
            GovernanceProposalRecord {
                proposer: ALICE_ID.clone(),
                kind: proposal.clone(),
                created_height: 1,
                status: GovernanceProposalStatus::Proposed,
            },
        );
        let referendum = tx
            .world
            .governance_referenda()
            .get("park")
            .expect("park")
            .clone();
        tx.world
            .governance_referenda_mut()
            .insert(hex::encode(fingerprint), referendum);
        ids.push(attempt.attempt().id);
        tx.world
            .put_parliament_attempt_for_testing(attempt.attempt().id, attempt)
            .expect("retain the attempt");
    }
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("commit the attempts");
    ids.sort_unstable();

    let read = |query: &PageQueryV1| {
        let JsonBody(answer) = parliament_attempts(&state, &ALICE_ID, query).expect("page");
        let ids = answer
            .attempts
            .iter()
            .map(|row| row.governance_attempt_id)
            .collect::<Vec<_>>();
        (ids, answer.next_cursor)
    };
    assert_eq!(read(&page(None, None)), (ids.clone(), None));
    assert_eq!(read(&page(None, Some("3"))), (ids.clone(), None));
    let (first, cursor) = read(&page(None, Some("2")));
    assert_eq!(first, ids[..2]);
    let cursor = cursor.expect("a third attempt follows");
    assert_eq!(
        read(&page(Some(&cursor), Some("2"))),
        (ids[2..].to_vec(), None)
    );
    let refused = referenda(&state, &ALICE_ID, &page(Some(&cursor), None)).unwrap_err();
    assert_eq!(code(refused), "invalid_cursor");

    let JsonBody(answer) = referenda(&state, &ALICE_ID, &page(None, None)).expect("referenda");
    let listed = answer
        .referenda
        .iter()
        .map(|row| row.referendum_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        listed,
        ["park"],
        "a typed proposal is voted on in Parliament"
    );
}

#[test]
fn proposal_kinds_are_the_published_ones() {
    let mut expected = super::super::GOVERNANCE_SUPPORTED_PROPOSAL_KINDS_V1.to_vec();
    // The SoraFS authority has its own intake, which the capabilities list by route.
    expected.push("SORAFS_AUTHORITY");
    assert_eq!(
        published_names("GovernanceParliamentAttemptRowV1", "proposal_kind"),
        expected
    );
    let deployment = deployment(&state_with(&[]), &ALICE_ID, 1);
    assert_eq!(proposal_kind(&deployment), "DEPLOY_CONTRACT");
}
