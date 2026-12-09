//! T3 positive and separate T4 Parliament histories. Every test starts a fresh signed fixture.

use iroha_fs::{PrivateDirectory, PublishMode};
use std::{collections::BTreeSet, fs, path::PathBuf};

use super::{
    Fixture,
    bootstrap::{self, governed},
    decision, policy, predecessor, settlement,
};
use eyre::{Result, ensure, eyre};
use integration_tests::process::output_with_timeout;
use iroha::blocking::Client;
use iroha_core::governance::parliament_anonymous::{
    AnonymousAttemptRejectionV1, AnonymousParliamentAttemptStateV1 as Attempt,
};
use iroha_data_model::{
    governance::{
        anonymous_ballot::{
            AnonymousRuntimeUpgradeRequestV1, BallotOutcomeV1,
            CreateAnonymousRuntimeUpgradeAttemptV1, ParliamentDecisionRuleV1,
        },
        types::{GovernanceAttemptId, GovernanceAttemptStatusV1, ParliamentBody, RiskTierV1},
    },
    isi::{InstructionBox, runtime_upgrade::AttestRuntimeSupportV1},
    runtime::lifecycle::{ChangeSetStatusV1, ChangeSetV1, RuntimeNoticeV1, RuntimeUpgradeActionV1},
    sumeragi_finality::keyed_state::StateKeyV1,
};

fn refuse(client: &Client, instruction: InstructionBox, reason: &str) -> Result<()> {
    let result = client
        .submit(instruction, crate::fee())
        .and_then(|hash| client.wait_for_transaction_applied(hash, Default::default()));
    let error = result.expect_err("negative transaction was accepted");
    ensure!(
        format!("{error:?}").contains(reason),
        "expected {reason}, received {error:?}"
    );
    Ok(())
}

fn short_notice() -> RuntimeNoticeV1 {
    RuntimeNoticeV1 {
        blocks: 4,
        ms: 0,
        approval_cushion_ms: 0,
    }
}

/// Before relay, bind each node's *own* signed reply to the target, committee member and selection.
fn attestation(f: &Fixture, seat: usize, change: &ChangeSetV1) -> Result<AttestRuntimeSupportV1> {
    let node = &f.network.peers()[seat];
    let json = node
        .client()
        .client()
        .post_runtime_attest_upgrade_json(&hex::encode(change.id()?.0))?;
    let instruction = governed::drafted_instruction(&json)?;
    let a = instruction
        .as_any()
        .downcast_ref::<AttestRuntimeSupportV1>()
        .ok_or_else(|| eyre!("expected one support attestation"))?
        .clone();
    a.attestation.verify()?;
    let fact = &a.attestation.attestation;
    ensure!(
        fact.validator == *node.id().public_key()
            && fact.change_set == change.id()?
            && fact.predecessor == change.predecessor
            && fact.successor == change.successor,
        "node drafted a different attestation"
    );
    Ok(a)
}

/// Check all three facts after the due block. Three valid signatures and a full roster with
/// insufficient elapsed time exercise different causes of the identical Lapsed status.
fn lapse(f: &Fixture, time_notice: bool) -> Result<ChangeSetV1> {
    let notice = RuntimeNoticeV1 {
        ms: if time_notice { 24 * 3600 * 1000 } else { 0 },
        ..short_notice()
    };
    let (change, instruction) = bootstrap::prepare(f, notice, 24)?;
    bootstrap::schedule(f, &change, instruction)?;
    let count = if time_notice { 4 } else { 3 };
    for seat in 0..count {
        crate::applied(&f.network.client(), attestation(f, seat, &change)?.into())?;
    }
    governed::carry_to_height(
        &f.network,
        &f.network.client(),
        change.effective_height,
        "T4 withheld support or elapsed time",
    )?;
    let cut = decision::certified_cut(f, change.effective_height)?;
    let ms = u64::try_from(cut.header().creation_time().as_millis())?;
    for peer in f.network.peers() {
        let view = governed::runtime_view(peer)?;
        let row = view
            .record(change.id()?)
            .ok_or_else(|| eyre!("missing lapsed record"))?;
        ensure!(
            row.status == ChangeSetStatusV1::Lapsed(change.effective_height)
                && row.change_set == change
                && row.attestations.len() == count
                && row.notice_elapsed(ms) != time_notice
                && view.selection_id_hex == change.predecessor.to_string(),
            "expected lapse with {count} attestations and elapsed={}",
            !time_notice
        );
    }
    Ok(change)
}

#[test]
#[ignore = "isolated four-peer history with one deliberately withheld attestation"]
fn three_of_four_lapses_and_even_a_fresh_certificate_cannot_replace_it() -> Result<()> {
    let f = predecessor()?;
    let lapsed = lapse(&f, false)?;
    let (fresh, replacement) = bootstrap::prepare(&f, short_notice(), 24)?;
    ensure!(
        fresh.id()? != lapsed.id()? && fresh.predecessor == lapsed.predecessor,
        "replacement must be a distinct still-timely schedule"
    );
    refuse(&f.network.client(), replacement, "definition_inactive")?;
    for peer in f.network.peers() {
        let view = governed::runtime_view(peer)?;
        ensure!(
            view.record(fresh.id()?).is_none()
                && view
                    .record(lapsed.id()?)
                    .is_some_and(|r| r.status == ChangeSetStatusV1::Lapsed(lapsed.effective_height))
                && view.selection_id_hex == lapsed.predecessor.to_string(),
            "replacement changed the lapsed history"
        );
    }
    Ok(())
}

#[test]
#[ignore = "isolated four-peer history whose signed time notice cannot have elapsed"]
fn even_four_valid_supports_lapse_before_elapsed_time() -> Result<()> {
    lapse(&predecessor()?, true)?;
    Ok(())
}

#[test]
#[ignore = "isolated four-peer history with two independently signed bootstrap certificates"]
fn a_second_timely_certificate_after_activation_creates_no_other_schedule() -> Result<()> {
    let f = predecessor()?;
    let (other, instruction) = bootstrap::prepare(&f, short_notice(), 100)?;
    let first = bootstrap::activate(&f)?;
    ensure!(
        crate::tip(&f.network.client())? + 4 < other.effective_height,
        "second control ran past its notice"
    );
    refuse(&f.network.client(), instruction, "definition_inactive")?;
    for peer in f.network.peers() {
        let view = governed::runtime_view(peer)?;
        ensure!(
            view.record(other.id()?).is_none()
                && view.record(first.id()?).is_some_and(
                    |r| r.status == ChangeSetStatusV1::Activated(first.effective_height)
                )
                && view.selection_id_hex == first.successor.to_string(),
            "second certificate affected the active root"
        );
    }
    Ok(())
}

#[test]
#[ignore = "isolated four-peer history for two independently authenticated authority refusals"]
fn another_citizen_cannot_propose_and_an_unrelated_attestation_cannot_use_the_lane() -> Result<()> {
    let f = predecessor()?;
    let parliament = bootstrap::activate(&f)?;
    let (_, change) = policy::commit_and_draft(&f, &parliament)?;
    let other = f.citizens.join("citizen-02.client.toml");
    let (config, _) =
        iroha::config::Config::load_bytes_with_musubi_publication(&other, &fs::read(&other)?)
            .map_err(|_| eyre!("cannot read disposable citizen config"))?;
    ensure!(
        config.account != f.proposer && config.network_id == f.network.network_id(),
        "wrong negative signer"
    );
    refuse(
        &Client::new(config)?,
        CreateAnonymousRuntimeUpgradeAttemptV1 {
            request: AnonymousRuntimeUpgradeRequestV1::Initial {
                action: RuntimeUpgradeActionV1::Schedule(change.clone()),
                provenance: Vec::new(),
            },
        }
        .into(),
        "CanProposeRuntimeChangeSet",
    )?;
    // Use a valid committee signature. Change only the approved change-set identity and its
    // predecessor/successor context to the real draft that Parliament has *never* approved.
    let row = crate::record(&f.network.peers()[0], &hex::encode(parliament.id()?.0))?
        .ok_or_else(|| eyre!("lost activated certificate"))?;
    let mut fact = row
        .attestations
        .first()
        .ok_or_else(|| eyre!("lost validator support"))?
        .attestation
        .clone();
    let peer = f
        .network
        .validators()
        .iter()
        .find(|p| p.id().public_key() == &fact.validator)
        .ok_or_else(|| eyre!("attesting validator not in fixture"))?;
    fact.change_set = change.id()?;
    fact.predecessor = change.predecessor;
    fact.successor = change.successor;
    fact.valid_from = crate::tip(&f.network.client())?;
    fact.valid_until = change.effective_height + 1;
    let signed = fact.sign(crate::signer(&f.network, &peer.id())?.private_key())?;
    signed.verify()?;
    refuse(
        &f.network.client(),
        AttestRuntimeSupportV1 {
            attestation: signed,
        }
        .into(),
        "governance module",
    )?;
    for peer in f.network.peers() {
        ensure!(
            crate::record(peer, &hex::encode(change.id()?.0))?.is_none()
                && crate::selection(peer)?.id()? == parliament.successor,
            "refused authorities changed the rooted selection"
        );
    }
    Ok(())
}

fn attempt(f: &Fixture, id: GovernanceAttemptId) -> Result<Attempt> {
    let bytes = f
        .network
        .client()
        .client()
        .anonymous_parliament_attempt(&id)?;
    let state: Attempt = norito::decode_from_bytes(&bytes)?;
    state.validate(&f.network.network_id())?;
    ensure!(state.attempt().id == id, "wrong attempt");
    Ok(state)
}

fn vote_file(f: &Fixture, name: &str, choices: &[&str]) -> Result<PathBuf> {
    let private = PrivateDirectory::open(&f.citizens)?;
    private.write_atomic(name, choices.join("\n").as_bytes(), PublishMode::CreateNew)?;
    private.sync()?;
    Ok(f.citizens.join(name))
}

#[test]
#[ignore = "isolated four-peer T4 history with binding votes withheld through closure"]
fn subquorum_casting_rejects_without_any_g3_receipt_or_schedule() -> Result<()> {
    let f = predecessor()?;
    let parliament = bootstrap::activate(&f)?;
    decision::drive_and_check(
        &f,
        &parliament,
        9,
        |launch, timeout, _| {
            let path = vote_file(&f, "noquorum-votes", &["withhold"; 9])?;
            let mut command = launch()?;
            command.arg("--policy-votes").arg(path);
            Ok(output_with_timeout(command, timeout)?)
        },
        |_, exact, id, _, _| {
            let state = attempt(&f, id)?;
            let Some(AnonymousAttemptRejectionV1::Ballot(closure)) = state.rejection() else {
                return Err(eyre!("not a ballot rejection"));
            };
            ensure!(
                state.attempt().status == GovernanceAttemptStatusV1::Rejected
                    && closure.outcome == BallotOutcomeV1::NoQuorum
                    && closure.seats == 9
                    && closure.accepted_ballots == 0
                    && state.certificate().is_none()
                    && state.execution().is_none(),
                "unexpected quorum, certification or execution"
            );
            let selectors = [
                StateKeyV1 {
                    table: "world.parliament_anonymous_attempts".into(),
                    key: norito::codec::encode_adaptive(&id),
                },
                StateKeyV1 {
                    table: "world.parliament_anonymous_runtime_enactments".into(),
                    key: norito::codec::encode_adaptive(&id),
                },
                StateKeyV1 {
                    table: "world.runtime_change_sets".into(),
                    key: norito::codec::encode_adaptive(&exact.id()?),
                },
            ];
            let (cut, batches) = decision::current_rows(&f, &selectors)?;
            let block = decision::certified_cut(&f, cut)?;
            for (peer, rows) in f.network.peers().iter().zip(batches) {
                let selected = crate::selection(peer)?;
                ensure!(
                    selected.id()? == parliament.successor,
                    "NoQuorum changed the selection"
                );
                let schema = decision::witness_schema(&selected)?;
                rows.verify(&block, &schema, &selectors)?;
                for (i, row) in rows.rows.iter().enumerate() {
                    if i == 0 {
                        ensure!(
                            row.value.as_ref() == Some(&norito::codec::encode_adaptive(&state)),
                            "NoQuorum state is not the certified original"
                        );
                    } else {
                        ensure!(
                            row.value.is_none(),
                            "NoQuorum produced a receipt or schedule"
                        );
                    }
                }
            }
            Ok(())
        },
    )?;
    Ok(())
}

#[test]
#[ignore = "T3 full campaign, 3600-block epoch, one-second cadence, four stopped Strict replays"]
fn t3_long_policy_runs_through_spartan_activation_and_payout() -> Result<()> {
    ensure!(
        std::env::var("TAIRA_PARLIAMENT_CAMPAIGN_PROFILE").as_deref() == Ok("t3"),
        "request the t3 signed genesis"
    );
    let f = predecessor()?;
    let parliament = bootstrap::activate(&f)?;
    let change = decision::enact(&f, &parliament)?;
    settlement::full_campaign(&f, &change)
}

#[test]
fn nine_policy_seats_cannot_trigger_narrow_confirmation() -> Result<()> {
    let rule = ParliamentDecisionRuleV1::StrictAyeMajority;
    for aye in 0..=9 {
        for nay in 0..=9 - aye {
            for abstain in 0..=9 - aye - nay {
                ensure!(
                    !rule
                        .decide(
                            ParliamentBody::PolicyJury,
                            RiskTierV1::Constitutional,
                            9,
                            aye,
                            nay,
                            abstain
                        )?
                        .narrow,
                    "nine Policy seats allowed narrow approval"
                );
            }
        }
    }
    let larger = rule.decide(
        ParliamentBody::PolicyJury,
        RiskTierV1::Constitutional,
        21,
        11,
        10,
        0,
    )?;
    ensure!(
        larger.outcome == BallotOutcomeV1::Approved && larger.narrow,
        "21-seat confirmation control is unreachable"
    );
    Ok(())
}

#[test]
#[ignore = "separate 32-citizen T4 history with 21 mixed Policy votes and nine fresh Confirmation voters"]
fn eleven_to_ten_policy_requires_nine_disjoint_confirmation_seats() -> Result<()> {
    let f = super::predecessor_with_citizens::<32>(8)?;
    let parliament = bootstrap::activate(&f)?;
    decision::drive_and_check(
        &f,
        &parliament,
        21,
        |launch, timeout, _| {
            let mut votes = vec!["aye"; 11];
            votes.extend(["nay"; 10]);
            let plan = vote_file(&f, "narrow-policy-votes", &votes)?;
            let genesis = f.citizens.join("original-genesis.nrt");
            fs::write(
                &genesis,
                f.network.native_genesis_provisioning_bundle()?.signed_wire,
            )?;
            let mut command = launch()?;
            command
                .arg("--policy-votes")
                .arg(plan)
                .arg("--citizen-genesis")
                .arg(genesis);
            Ok(output_with_timeout(command, timeout)?)
        },
        |policy, change, id, finding, evidence| {
            let state = decision::verify_decision(
                &f,
                policy,
                &parliament,
                change,
                id,
                finding,
                evidence,
                (32, 11, 10),
            )?;
            let expected = |role| state.body(role).ok_or_else(|| eyre!("jury not seated"));
            let jury = expected(ParliamentBody::PolicyJury)?;
            let confirmation = expected(ParliamentBody::ConfirmationJury)?;
            let voters = jury
                .seats()
                .iter()
                .map(|s| s.member.clone())
                .collect::<BTreeSet<_>>();
            ensure!(
                voters.len() == 21
                    && confirmation.seats().len() == 9
                    && confirmation
                        .seats()
                        .iter()
                        .all(|s| !voters.contains(&s.member)),
                "Confirmation overlaps the sealed Policy jury"
            );
            let final_cert = state
                .certificate()
                .ok_or_else(|| eyre!("missing G3 certificate"))?;
            let ballot = |role| {
                final_cert
                    .body(role)
                    .and_then(|b| b.ballot())
                    .map(|b| &b.closure)
                    .ok_or_else(|| eyre!("missing jury result"))
            };
            let a = ballot(ParliamentBody::PolicyJury)?;
            let b = ballot(ParliamentBody::ConfirmationJury)?;
            ensure!(
                a.narrow
                    && b.aye == 9
                    && b.seats == 9
                    && b.outcome == BallotOutcomeV1::Approved
                    && b.opening_anchor.height > a.closure_anchor.height,
                "a narrow Policy result reached G3 without the later disjoint confirmation"
            );
            Ok(())
        },
    )?;
    Ok(())
}
