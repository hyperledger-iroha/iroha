//! Display the committed pipeline, the citizen actions available and the next deadlines.

use super::{Action, Attempt, ballot_board, closing_time, next_actions, read_attempt};
use crate::{Run, RunContext, gov::shared::print_with_summary};
use eyre::Result;
use iroha_data_model::governance::{
    anonymous_ballot::{AnonymousParliamentTransitionV1 as Intent, ParliamentBallotBoardRecordV1},
    types::{GovernanceAttemptId, ParliamentBody},
};

/// Print the attempt's pipeline, outstanding citizen actions, pulse slots and UTC deadlines.
#[derive(Debug, clap::Args)]
pub struct Plan {
    /// Committed anonymous Parliament attempt identifier.
    #[arg(long)]
    attempt: GovernanceAttemptId,
}

fn date(ms: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|time| {
            time.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_else(|| format!("{ms} ms since epoch"))
}

fn render(
    state: &Attempt,
    board: Option<&(ParliamentBody, ParliamentBallotBoardRecordV1)>,
    now_ms: u64,
) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for required in &state.policy().required_bodies {
        let body = required.body;
        let latest = state
            .generations()
            .iter()
            .rev()
            .flat_map(|g| g.elections())
            .find(|e| e.body() == body);
        let mut line = norito::json::to_json(&body)?;
        if let Some(election) = latest {
            line.push_str(&format!(
                "   election {}   {} accepted / {} invited",
                election.id().to_hex(),
                election.accepted().len(),
                election.primaries().len() + election.alternates().len()
            ));
        }
        if let Some(sealed) = state.body(body) {
            line.push_str(&format!(
                "   instance {}   {} seated",
                sealed.sealed_body().body_instance_id.to_hex(),
                sealed.seats().len()
            ));
            if state.result(body).is_some() {
                line.push_str("   concluded");
            } else if let Some(current) = sealed.current_phase() {
                line.push_str(&format!("   {:?}", current.phase));
                if let Some(finding) = sealed.finding()
                    && state.finding_close_ms(body).is_some()
                {
                    let mut endorsements = std::collections::BTreeMap::new();
                    for root in finding.endorsements().values() {
                        *endorsements.entry(root).or_insert(0usize) += 1;
                    }
                    let best = endorsements.values().max().copied().unwrap_or_default();
                    let quorum = (2 * sealed.seats().len()).div_ceil(3);
                    line.push_str(&format!("   leading root {best}/{quorum} endorsements"));
                }
            }
        } else if latest.is_none() {
            line.push_str(if body == ParliamentBody::ConfirmationJury {
                "   conditional on narrow approval"
            } else {
                "   awaiting election"
            });
        }
        lines.push(line);
    }
    // The operator chooses a real root before signing. This projection only classifies
    // the next actions and never emits a signing payload.
    for action in next_actions(state, board, now_ms, [1; 32])? {
        match action {
            Action::Transition {
                account: Some(a),
                intent: Intent::RecordInvitationResponse(r),
            } => lines.push(format!(
                "Respond   {}   --body {}   election {}",
                a,
                norito::json::to_json(&r.body)?,
                r.election_attempt_id.to_hex()
            )),
            Action::Credential { election, seat } => lines.push(format!(
                "Register credential   {}   election {}   assignment {}",
                seat.member,
                election.to_hex(),
                seat.assignment_id.to_hex()
            )),
            Action::Transition {
                account: Some(a),
                intent: Intent::EndorsePublicFinding(e),
            } => lines.push(format!(
                "Endorse finding   {}   instance {}",
                a,
                e.body_instance_id.to_hex()
            )),
            Action::Transition { intent, .. } => lines.push(format!("Submit {intent:?}")),
            Action::Ballot { .. } => (), // The board only reveals aggregate turnout.
        }
    }
    for height in state.awaiting_slots() {
        lines.push(format!("Height {height}   sortition beacon pulse"));
    }
    for due in state.lifecycle_items()? {
        let role = due
            .item
            .body()
            .map_or_else(String::new, |b| format!("   {b:?}"));
        lines.push(format!("{}   {}{role}", date(due.due_ms), due.item.name()));
    }
    if let Some((role, board)) = board {
        if let Some(clock) = board.casting_clock {
            lines.push(format!(
                "{role:?}   casting clock height {}   {} / {} ballots accepted",
                clock.height,
                board.entries.len(),
                board.context.seats
            ));
            if let Some(close) = closing_time(board) {
                lines.push(format!("{}   close ballot", date(close)));
            }
        } else if let Some(opening) = board.opening {
            lines.push(format!(
                "Height {}   establish {role:?} casting clock",
                opening.height.saturating_add(1)
            ));
        } else if let Some(open_at) = board.opening_at_ms {
            lines.push(format!("{}   open {role:?} ballot", date(open_at)));
        }
    }
    if let Some(deadline) = state.enactment_due_ms() {
        lines.push(format!(
            "{}   enact certified runtime upgrade",
            date(deadline)
        ));
    }
    Ok(lines)
}

impl Run for Plan {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client = context.client_from_config()?;
        let state = read_attempt(&client, &self.attempt)?;
        let board = ballot_board(&client, &state)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .try_into()?;
        let lines = render(&state, board.as_ref(), now)?;
        let snapshot = state.attempt();
        let id = snapshot.id.to_hex();
        let stage = format!("{:?}", snapshot.stage);
        let status = format!("{:?}", snapshot.status);
        let summary = format!("Attempt {id}   {status}   {stage}\n{}", lines.join("\n"));
        print_with_summary(
            context,
            Some(summary),
            &norito::json!({"attempt":id,"stage":stage,"status":status,"schedule":lines}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_cut_lists_body_identifiers_and_successor_height() {
        let state: Attempt = norito::decode_from_bytes(include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/governance/anonymous_ballot_http_v1/attempt.nrt"
        )))
        .unwrap();
        let board: ParliamentBallotBoardRecordV1 =
            norito::decode_from_bytes(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/governance/anonymous_ballot_http_v1/board.nrt"
            )))
            .unwrap();
        let role = board.context.body_context.body_role;
        let opening = board.opening.unwrap();
        let id = board.body_instance_id.to_hex();
        let lines = render(&state, Some(&(role, board)), opening.timestamp_ms).unwrap();
        assert!(
            lines
                .iter()
                .any(|line| line.contains(&id) && line.contains("3 seated"))
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains(&format!("Height {}   establish", opening.height + 1)))
        );
        assert_eq!(date(1000), "1970-01-01T00:00:01Z");
    }
}
