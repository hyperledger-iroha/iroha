import { buildParliamentTransitionInstruction } from "../../../index.js";

const id = "01".repeat(32);
const built = buildParliamentTransitionInstruction({
  governanceAttemptId: id,
  transition: {
    transition: "RecordInvitationResponse",
    payload: { election_attempt_id: id, body: "rules-committee", decision: { decision: "Accept" } },
  },
});
const attempt: string = built.SubmitParliamentLifecycleTransitionV1.governance_attempt_id;
buildParliamentTransitionInstruction({
  governanceAttemptId: id,
  transition: {
    transition: "EndorsePublicFinding",
    payload: { body_instance_id: id, result_root: Array<number>(32).fill(1) },
  },
});
buildParliamentTransitionInstruction({
  governanceAttemptId: id,
  // @ts-expect-error a private-ballot dropout is not part of the SDK's public transitions.
  transition: { transition: "RecordBallotDropout", payload: { ballot_attempt_id: id } },
});
buildParliamentTransitionInstruction({
  governanceAttemptId: id,
  // @ts-expect-error closing a body is a management transition, not a member's own action.
  transition: { transition: "SealBodyRoster", payload: { election_attempt_id: id } },
});
void attempt;
