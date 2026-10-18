import type { GameAdmissionParticipantV1, GameParticipantV1, GameOutcomeV1,
  GamePayoutAllocationV1, GamePayoutPolicyV1 } from "../../../game.js";

const policy: GamePayoutPolicyV1 = { kind: "verified_allocations", value: null };
const exact: GamePayoutAllocationV1 = { slot: 0, amount: "0.0000000000000000000000000001" };
const race: GameOutcomeV1 = { terminal_tick: 120, winner_slots: [0], allocations: [], result: [] };
const arena: GameOutcomeV1 = { ...race, allocations: [exact] };
// @ts-expect-error allocations are mandatory even for a no-payout outcome
const incomplete: GameOutcomeV1 = { terminal_tick: 120, winner_slots: [], result: [] };
// @ts-expect-error exact quantities never accept floating-point numbers
const rounded: GamePayoutAllocationV1 = { slot: 0, amount: 0.1 };
// @ts-expect-error no alternate policy spelling is admitted
const alias: GamePayoutPolicyV1 = { kind: "VerifiedAllocations", value: null };
declare const admitted: GameAdmissionParticipantV1;
declare const retained: GameParticipantV1;
const admission: GameAdmissionParticipantV1 = { ...admitted, deposit: "1234567890123456789012345678.5" };
const participant: GameParticipantV1 = { ...retained, deposit: "2.75" };
const { deposit: removed, ...withoutDeposit } = admission;
// @ts-expect-error the immutable admission always commits the exact deposit
const absent: GameAdmissionParticipantV1 = withoutDeposit;
// @ts-expect-error retained participant deposits use the same exact quantity representation
const roundedDeposit: GameParticipantV1 = { ...participant, deposit: 2.75 };
void [policy, exact, race, arena, incomplete, rounded, alias, admission, participant, removed, absent, roundedDeposit];
