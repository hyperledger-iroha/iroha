/** Shared instruction identities and exact payload ceilings for native game codecs. */
export const STOCK_REPLAY_PROFILE_ID_V1 = "7bbf99ac933e9094a86349def9b201a221eb92a710f8ad1fae05fa99edc6654d";
export const STOCK_APPLICATION_ID_V1 = "faeeab588130c3f6175e85d6b82db1704664ed7656a107a475c2de575bd7c695";
export const EXECUTION_PROOF_MAX_ENVELOPE_BYTES_V1 = 4 * 1024 * 1024;
export const GAME_ADMISSION_MAX_ACCOUNT_ENCODED_BYTES_V1 = 32768;
export const GAME_ADMISSION_MAX_NFT_ENCODED_BYTES_V1 = 1024;
export const GAME_ADMISSION_MAX_BYTES_V1 = 1024 * 1024;
const EXECUTION_VALUE_NAMES_V1 = new Set(["ExecutionProofEnvelopeV1", "VerifyExecutionProofV1", "SettleGameSessionV1", "SettleStockSessionV1", "RaceProofPayloadV1"]);
/** Preserve the exact execution and admission payload corridors for every catalog. */
export function gameValueMaximumBytesV1(name) {
  if (name === "ArenaTermsV1" || name === "ArenaResultV1") return 65_536;
  if (name === "ArenaParticipantV1") return 4096;
  if (name === "GameAdmissionCommitmentV1") return 1024 * 1024 + 64;
  return EXECUTION_VALUE_NAMES_V1.has(name) ? EXECUTION_PROOF_MAX_ENVELOPE_BYTES_V1 : 1024 * 1024;
}
export const GAME_INSTRUCTION_NAMES_V1 = Object.freeze([
  "OpenGameSessionV1", "JoinGameSessionV1", "StartGameSessionV1", "CommitGameCheckpointV1",
  "ChallengeGameSessionV1", "CommitGameInputsV1", "RevealGameInputsV1", "AdvanceGameDeadlineV1",
  "SettleGameSessionV1", "ExpireGameSessionV1", "ClaimGamePayoutV1", "StakeGameItemV1", "RegisterExecutionProofProfileV1", "VerifyExecutionProofV1",
  "CommitStockCheckpointV1", "SettleStockSessionV1",
]);
export const GAME_INSTRUCTION_WIRE_IDS_V1 = Object.freeze(
  GAME_INSTRUCTION_NAMES_V1.map((name) => `iroha.instruction.v1::game::${name}`),
);
