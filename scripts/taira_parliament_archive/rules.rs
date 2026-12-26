//! Replay the decisions common to the two historical attempts. The signed
//! candidate snapshot is an input. This module cannot establish the State
//! predicate that selected the candidates, or admit another action.
use super::*;
use archive::{Request, Window};
use iroha_core::governance::{
    parliament::aligned_sortition_pulse_height_v1, parliament_anonymous::AnonymousFindingVerdictV1,
};
use iroha_data_model::{
    governance::{
        anonymous_ballot::{
            AnonymousBodyResultV1, AnonymousParliamentTransitionV1 as Transition,
            BodyDecisionModeV1, GovernanceLifecycleItemV1 as Item,
        },
        types::parliament_quorum_seats_v1,
    },
    isi::governance::ParliamentInvitationDecisionV1,
};

fn authority(network: &NetworkId, raw: &[u8]) -> AccountId {
    let tx: TransactionEntrypoint = decode_adaptive(raw).expect("governance transaction");
    assert!(encode_adaptive(&tx) == raw);
    let TransactionEntrypoint::External(tx) = tx else {
        panic!("ordinary input required")
    };
    assert!(tx.network_id() == Some(network));
    tx.verify_signature().expect("signed governance authority");
    tx.authority().clone()
}

fn due(start: u64, duration: u64) -> u64 {
    start.checked_add(duration).expect("deadline overflow")
}
fn key(at: GovernanceAnchorV1) -> (u64, u32) {
    (at.height, at.position)
}
fn follows(later: GovernanceAnchorV1, earlier: GovernanceAnchorV1, duration: u64) -> bool {
    key(later) > key(earlier)
        && later.timestamp_ms > earlier.timestamp_ms
        && later.timestamp_ms >= due(earlier.timestamp_ms, duration)
}
fn stage(body: ParliamentBody) -> GovernanceStageV1 {
    use GovernanceStageV1 as S;
    use ParliamentBody::*;
    match body {
        RulesCommittee => S::Rules,
        AgendaCouncil => S::Agenda,
        InterestPanel => S::Interest,
        ReviewPanel => S::Review,
        CoordinationCouncil => S::Coordination,
        MpcCommittee => S::Mpc,
        FmaCommittee => S::Fma,
        OversightCommittee => S::Oversight,
        PolicyJury => S::PolicyJury,
        ConfirmationJury => S::ConfirmationJury,
    }
}

pub fn verify(state: &Enacted, network: &NetworkId, window: &Window) {
    use DeliberationPhaseV1::*;
    use ParliamentBody::*;
    let policy = &state.policy;
    policy.validate().expect("frozen policy");
    let cycle = &policy.lifecycle_policy;
    let sort = &policy.sortition_policy;
    let required: Vec<_> = policy
        .required_bodies
        .iter()
        .filter(|b| b.body != ConfirmationJury)
        .map(|b| b.body)
        .collect();
    assert!(required.last() == Some(&PolicyJury));
    assert_eq!(required.len(), state.results.len());
    assert!(
        window
            .timestamps
            .values()
            .zip(window.timestamps.values().skip(1))
            .all(|(a, b)| a < b)
    );
    let mut expected = BTreeMap::new();
    let mut expect = |at: GovernanceAnchorV1, item: Item| {
        assert_eq!(window.timestamps[&at.height], at.timestamp_ms);
        assert!(expected.insert(key(at), item).is_none());
    };
    let created = window.timestamps.first_key_value().unwrap().0 + 1;
    let qualification = &state.qualification;
    let start = qualification.started().unwrap();
    let end = qualification.ended().unwrap();
    assert_eq!(qualification.created_at_ms(), window.timestamps[&created]);
    assert!(start.height > created && start.timestamp_ms > qualification.created_at_ms());
    assert!(qualification.early_close_ms().is_none());
    assert!(follows(end, start, cycle.qualification_window_ms));
    expect(start, Item::StartQualification);
    expect(end, Item::EndQualification);
    let [generation] = state.generations.as_slice() else {
        panic!("expected one initial generation")
    };
    assert!(generation.request_height() >= end.height);
    let earliest = due(generation.request_height(), sort.pulse_delay_blocks);
    assert_eq!(
        aligned_sortition_pulse_height_v1(earliest, sort.pulse_cadence_blocks),
        Some(generation.slot())
    );
    let candidates = generation.candidates();
    assert!(!candidates.is_empty() && candidates.len() <= 65536);
    assert!(candidates.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(encode_adaptive(&candidates.to_vec()).len() <= 8 * 1024 * 1024);
    let AnonymousGenerationStatusV1::Drawn(draw) = generation.status() else {
        panic!("missing pulse")
    };
    assert!(draw.at.height >= generation.slot());
    let pulse = window.pulse.as_ref().unwrap();
    assert!(pulse.network_id == *network && pulse.height == generation.slot());
    assert!(pulse.pulse_id == *draw.pulse_id.as_bytes());
    assert!(
        iroha_core::beacon::global_threshold_beacon_governance_seed_v1(pulse, generation.slot())
            == draw.pulse_output
    );
    assert!(
        generation
            .elections()
            .iter()
            .map(|e| e.body())
            .eq(required.iter().copied())
    );
    expect(
        draw.at,
        Item::DrawGeneration {
            slot: generation.slot(),
        },
    );

    // Inputs are ordered by original block/transaction/instruction position.
    let deadline = due(draw.at.timestamp_ms, cycle.invitation_window_ms);
    let mut accepted = BTreeSet::new();
    let mut facts = prefixes::Inputs::default();
    let mut votes: BTreeMap<BodyInstanceId, BTreeMap<AssignmentId, [u8; 32]>> = BTreeMap::new();
    let mut concluded = BTreeMap::new();
    let mut initial = 0;
    for (height, raw, request) in &window.requests {
        let member = authority(network, raw);
        let time = window.timestamps[height];
        let Request::Transition(input) = request else {
            continue;
        };
        assert!(input.governance_attempt_id == state.attempt.id);
        match input.transition {
            Transition::RegisterInitialSortition => {
                assert_eq!(*height, generation.request_height());
                initial += 1;
            }
            Transition::RecordInvitationResponse(response) => {
                assert!(response.decision == ParliamentInvitationDecisionV1::Accept);
                assert!((draw.at.timestamp_ms..deadline).contains(&time));
                let election = generation
                    .elections()
                    .iter()
                    .find(|e| e.id() == response.election_attempt_id)
                    .unwrap();
                assert!(election.body() == response.body);
                let assignment = AssignmentId::derive_checked_v1(election.id(), &member).unwrap();
                assert!(election.accepted().contains(&assignment) && accepted.insert(assignment));
                assert!(facts.invitations.insert(assignment, *height).is_none());
            }
            Transition::EndorsePublicFinding(input) => {
                let id = input.body_instance_id;
                let body = state
                    .bodies
                    .values()
                    .find(|b| b.sealed_body().body_instance_id == id)
                    .unwrap();
                let seat = body
                    .seats()
                    .iter()
                    .find(|s| s.member == member)
                    .expect("seated signer");
                let reflection = body.phases().last().unwrap().entered_at.timestamp_ms;
                assert!(
                    (reflection..due(reflection, cycle.public_finding_window_ms)).contains(&time)
                );
                assert!(!concluded.contains_key(&id) && input.result_root != [0; 32]);
                let tally = votes.entry(id).or_default();
                assert!(
                    facts
                        .endorsements
                        .insert(seat.assignment_id, *height)
                        .is_none()
                );
                assert!(
                    tally
                        .insert(seat.assignment_id, input.result_root)
                        .is_none()
                );
                let quorum =
                    parliament_quorum_seats_v1(body.seats().len().try_into().unwrap()) as usize;
                let witness: Vec<_> = tally
                    .iter()
                    .filter(|(_, root)| **root == input.result_root)
                    .map(|(id, _)| *id)
                    .collect();
                if witness.len() == quorum {
                    assert!(
                        concluded
                            .insert(id, (input.result_root, witness, time))
                            .is_none()
                    );
                }
            }
            _ => panic!("unexpected transition"),
        }
    }
    assert_eq!(initial, 1);
    for input in &window.registrations {
        assert!((draw.at.timestamp_ms..deadline).contains(&window.timestamps[&input.height]));
        let member = authority(network, &input.entry);
        let election = state.bodies[&PolicyJury].sealed_body().election_attempt_id;
        let id = AssignmentId::derive_checked_v1(election, &member).unwrap();
        assert!(accepted.insert(id));
        assert!(facts.invitations.insert(id, input.height).is_none());
    }
    let mut entry = end;
    for election in generation.elections() {
        let body = election.body();
        assert_eq!(election.sequence(), 0);
        assert!(election.accepted().iter().all(|id| accepted.remove(id)));
        let record = &state.bodies[&body];
        let result = &state.results[&body];
        let a = &state.attempt;
        result
            .validate(a.proposal_content_id, a.id, a.risk_tier, policy)
            .expect("body certificate");
        let sealed = record.sealed_at();
        assert!(follows(sealed, draw.at, cycle.invitation_window_ms));
        expect(
            sealed,
            Item::CloseInvitations {
                body,
                election: election.id(),
            },
        );
        let phases = record.phases();
        let windows = [
            (Orientation, cycle.orientation_window_ms),
            (Evidence, cycle.evidence_window_ms),
            (Questions, cycle.questions_window_ms),
            (Responses, cycle.responses_window_ms),
            (Deliberation, cycle.deliberation_window_ms),
        ];
        assert_eq!(phases.len(), windows.len() + 1);
        let first = if key(entry) > key(sealed) {
            entry
        } else {
            sealed
        };
        assert!(phases[0].entered_at == first);
        for (pair, (phase, interval)) in phases.windows(2).zip(windows) {
            assert!(pair[0].phase == phase && pair[0].early_close_ms.is_none());
            assert!(follows(pair[1].entered_at, pair[0].entered_at, interval));
            expect(pair[1].entered_at, Item::AdvancePhase { body, phase });
        }
        let last = phases.last().unwrap();
        assert!(last.phase == Reflection && last.early_close_ms.is_none());
        let instance = record.sealed_body().body_instance_id;
        match &result.result {
            AnonymousBodyResultV1::PublicFinding(certificate) => {
                assert!(BodyDecisionModeV1::of(body) == BodyDecisionModeV1::PublicFinding);
                let finding = record.finding().unwrap();
                assert!(finding.excluded().is_empty());
                assert!(votes.remove(&instance).as_ref() == Some(finding.endorsements()));
                let (root, quorum, when) = concluded.remove(&instance).unwrap();
                let decision = finding.decision().unwrap();
                let AnonymousFindingVerdictV1::Quorum {
                    result_root,
                    witness,
                } = &decision.verdict
                else {
                    panic!("no quorum")
                };
                assert!(root == *result_root && quorum == *witness && when == decision.decided_ms);
                assert!(
                    certificate.result_root == root
                        && certificate.finding.endorsing_assignments == quorum
                );
                entry = finding.concluded_at().unwrap();
                assert!(entry.timestamp_ms > when && entry.height == result.result_height);
                expect(entry, Item::ConcludeFinding { body, instance });
            }
            AnonymousBodyResultV1::Ballot(ballot) => {
                assert!(
                    body == PolicyJury
                        && !ballot.requires_confirmation()
                        && record.finding().is_none()
                );
                let closure = &ballot.closure;
                assert!(
                    closure.opening_anchor.timestamp_ms
                        >= last.entered_at.timestamp_ms.max(due(
                            sealed.timestamp_ms,
                            policy.binding.unwrap().vote_notice_ms
                        ))
                );
                expect(closure.opening_anchor, Item::OpenBallot { body });
                expect(closure.closure_anchor, Item::CloseBallot { body });
                assert!(
                    state.execution.unwrap().at.timestamp_ms
                        >= due(
                            closure.closure_anchor.timestamp_ms,
                            cycle.enactment_delay_ms
                        )
                );
            }
        }
    }
    assert!(accepted.is_empty() && votes.is_empty() && concluded.is_empty());
    let mut next = 0;
    let mut current = GovernanceStageV1::Qualification;
    for (at, pass) in &window.passes {
        assert!(pass.governance_attempt_id == state.attempt.id);
        assert!(expected.remove(&key(*at)) == Some(pass.item));
        let mut status = GovernanceAttemptStatusV1::Active;
        match pass.item {
            Item::EndQualification => current = stage(required[0]),
            Item::ConcludeFinding { body, .. } => {
                assert!(required[next] == body);
                next += 1;
                current = stage(required[next]);
            }
            Item::CloseBallot { body } => {
                assert!(required[next] == body);
                status = GovernanceAttemptStatusV1::Certified;
                current = GovernanceStageV1::Enactment;
            }
            _ => {}
        }
        assert!(pass.status == status && pass.stage == current);
        facts.check(state, *at, pass);
    }
    assert!(expected.is_empty() && current == GovernanceStageV1::Enactment);
}

/// Check only the published scope and bindings. The native descriptor does not
/// carry the implementation, the owner's document, or the historical policy.
pub fn scope(cert: &TairaKeyedStateCertificateV1, tx: &[u8], time: u64, selection: &[u8]) {
    use iroha_data_model::runtime::{
        definition::{
            DefinitionDescriptorV1 as Definition, EntrypointV1, ImplementationCodeV1,
            RootSelectionV1,
        },
        lifecycle::{RootScopeV1, SelectionTransitionV1 as Change},
    };
    cert.verify().expect("public schedule signatures");
    let p = &cert.plan;
    let _ = authority(&p.network_id, tx);
    let change = &p.change_set;
    assert!(time > 0 && time <= p.expires_at_unix_ms);
    assert!(p.network_id == change.network && change.root == RootScopeV1::Universal);
    assert_eq!(
        hex::encode(p.network_id.as_bytes()),
        "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91"
    );
    assert_eq!(change.effective_height, 17201);
    assert!(change.effective_height >= due(17188, p.notice.blocks));
    assert_eq!(
        hex::encode(change.predecessor.0),
        "39ae412e4c8b40a167f0f8c8075c96d812f3c52295ef563733d0e818c5a18479"
    );
    assert_eq!(
        hex::encode(change.successor.0),
        "1699284d27115267a5171f2ae2ec7b9718378c1b780a0b0d8925d192dc329a2b"
    );
    let live: RootSelectionV1 = decode_adaptive(selection).expect("runtime selection");
    assert!(encode_adaptive(&live) == selection);
    let mut interfaces = BTreeMap::new();
    let mut storage = BTreeMap::new();
    let mut native = None;
    assert_eq!(change.publish.len(), 8);
    for definition in &change.publish {
        definition.validate().expect("published descriptor");
        let id = definition.id().unwrap();
        match definition {
            Definition::Interface(item) => {
                assert!(interfaces.insert(item.wire_id.as_str(), id).is_none())
            }
            Definition::Storage(item) => {
                assert!(storage.insert(item.namespace.as_str(), id).is_none())
            }
            Definition::Implementation(item) => assert!(native.replace((id, item)).is_none()),
            _ => panic!("out of scope publication"),
        }
    }
    assert!(interfaces.keys().copied().eq([
        "iroha.governance.parliament.anonymous.attempt.create.v1",
        "iroha.governance.parliament.anonymous.transition.submit.v1",
        "iroha.governance.parliament.credential.register.v1",
    ]));
    assert!(storage.keys().copied().eq([
        "world.parliament_anonymous_attempts",
        "world.parliament_anonymous_boards",
        "world.parliament_anonymous_due",
        "world.parliament_anonymous_registrations",
    ]));
    let (id, implementation) = native.unwrap();
    assert_eq!(
        hex::encode(id.0),
        "2942d3cb2901194ecda86f1b91fd92685efc37ce13bf039fb815544084a1c243"
    );
    let ImplementationCodeV1::Native {
        module,
        reference_closure,
    } = &implementation.code
    else {
        panic!("no native implementation")
    };
    assert!(module == "iroha.governance.parliament.anonymous.v1");
    // This reference is a domain-separated module-name commitment, not
    // authenticated source code or the preimage of the profile.
    let closure: [u8; 32] = iroha_crypto::Hash::new_from_chunks(&[
        b"iroha:runtime:addition:v1\0",
        module.as_bytes(),
        b"\0implementation",
    ])
    .into();
    assert!(reference_closure == &closure);
    let EntrypointV1::Instructions(wires) = &implementation.entrypoint else {
        panic!("no entrypoints")
    };
    let mut activated: BTreeSet<_> = interfaces.values().copied().collect();
    assert!(wires.iter().eq(activated.iter()));
    assert!(activated.insert(id));
    let mut installed: BTreeSet<_> = storage.values().copied().collect();
    for id in &installed {
        assert!(
            implementation.reads.contains(id)
                && implementation.writes.contains(id)
                && implementation.scans.contains(id)
        );
    }
    assert_eq!(change.transitions.len(), 11);
    for step in &change.transitions {
        match step {
            Change::InstallStorage(id) => {
                assert!(installed.remove(id) && live.installed_storage.contains(id))
            }
            Change::Activate(id) => assert!(activated.remove(id) && live.active.contains(id)),
            Change::Bind(binding) => {
                assert!(
                    binding.implementation == id
                        && interfaces.remove(binding.wire_id.as_str()) == Some(binding.interface)
                );
                assert!(live.bindings.contains(binding));
            }
            _ => panic!("unexpected selection change"),
        }
    }
    assert!(installed.is_empty() && activated.is_empty() && interfaces.is_empty());
}

#[cfg(test)]
mod tests {
    use super::*;
    fn anchor(height: u64, position: u32, timestamp_ms: u64) -> GovernanceAnchorV1 {
        GovernanceAnchorV1 {
            height,
            position,
            timestamp_ms,
        }
    }

    #[test]
    fn a_pass_cannot_backdate_or_shorten_a_window() {
        let prior = anchor(9, 2, 100);
        assert!(follows(anchor(10, 0, 105), prior, 5));
        assert!(!follows(anchor(10, 0, 104), prior, 5));
        assert!(!follows(anchor(9, 1, 110), prior, 5));
        assert!(!follows(anchor(10, 1, 100), prior, 0));
    }

    #[test]
    #[should_panic(expected = "deadline overflow")]
    fn an_overflow_never_makes_an_item_due() {
        let _ = due(u64::MAX, 1);
    }

    #[test]
    fn public_finding_quorum_uses_the_original_seats() {
        assert_eq!(
            (1..=8).map(parliament_quorum_seats_v1).collect::<Vec<_>>(),
            [1, 2, 2, 3, 4, 4, 5, 6]
        );
    }

    #[test]
    fn a_slot_must_be_the_first_eligible_cadence_boundary() {
        assert_eq!(aligned_sortition_pulse_height_v1(17, 6), Some(17));
        assert_eq!(aligned_sortition_pulse_height_v1(18, 6), Some(23));
        assert_eq!(aligned_sortition_pulse_height_v1(u64::MAX, 6), None);
    }
}
