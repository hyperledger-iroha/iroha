import type { NativeAccountIdentity, NetworkId } from "./index.js";
import type { ExecutionProofEnvelopeV1, GameOutcomeV1 } from "./game.js";
import type { BrowserFinalizedSignedTransaction } from "./transaction-codec.js";

/** Unprefixed lowercase 32-byte identifiers. Wire statements use checksummed Iroha hash literals. */
export const STOCK_APPLICATION_ID_V1: string;
export const STOCK_REPLAY_PROFILE_ID_V1: string;
export function stockCheckpointDigestV1(input: {
  networkIdBytes: Uint8Array;
  manifestBytes: Uint8Array;
  admissionBytes: Uint8Array;
  checkpointBytes: Uint8Array;
  replay: Uint8Array;
}): Uint8Array;
export function stockReplayProofBytesV1(sessionRecordBytes: Uint8Array): Uint8Array;
/** Convert Torii record JSON to canonical Norito bytes. This does not establish finality. */
export function canonicalStockSessionV1(recordJson: string, networkPrefix: number): Uint8Array;
/** Node builder. Returns the complete SettleStockSessionV1 value, ready for buildGameInstructionV1. */
export function deriveStockSettlementV1(sessionRecordBytes: Uint8Array, networkPrefix: number): {
  session_id: string;
  proof: ExecutionProofEnvelopeV1;
  outcome: GameOutcomeV1;
};

/** One exact on-chain sponsor program. The ledger never falls back to the signer. */
export interface StockFeeSponsorV1 {
  /** Canonical `<sponsor account>/<program name>`. */
  readonly programId: string;
  /** Immutable program revision as a positive decimal integer. */
  readonly programRevision: string;
}
/** As the four-argument form below, with the payer that the wallet chose. The signer pays when it is undefined. */
export function inspectStockEntryPayloadV1(
  signable: import("./transaction-codec.js").ValidatedBrowserTransactionSignable,
  assetDefinitionId: string, maxAmount: string,
  operation: "OpenGameSessionV1" | "JoinGameSessionV1" | "StartGameSessionV1" | "CommitStockCheckpointV1" | StockRecoveryOperationV1,
  feeSponsor: StockFeeSponsorV1 | undefined,
): { body: unknown; creationTimeMs: bigint; ttlMs: bigint | null };
export interface StockSettlementPinsV1 {
  readonly networkId: NetworkId;
  readonly networkPrefix: number;
  readonly authority: string;
  readonly signingPublicKey: Uint8Array;
  readonly nativeIdentity?: NativeAccountIdentity;
  readonly baseUrl?: string;
  readonly sessionId: string;
  readonly xorAssetDefinition: string;
  /** Exact positive Nexus cap chosen by the wallet. */
  readonly maxFee: string;
  /** Payer chosen by the wallet. The signer pays when this is absent. */
  readonly feeSponsor?: StockFeeSponsorV1;
  /** Torii inspection of the sponsor account. Required in a browser with `feeSponsor`. */
  readonly sponsorIdentity?: NativeAccountIdentity;
}
export interface StockVerificationInputV1 {
  readonly sessionRecordBytes: Uint8Array;
  readonly proofEnvelopeBytes: Uint8Array;
  readonly outcomeBytes: Uint8Array;
  readonly networkPrefix: number;
}
export interface StockVerificationReceiptV1 {
  readonly verified: true;
  readonly network_id: string;
  readonly application_id: string;
  readonly profile_id: string;
  readonly session_id: string;
  readonly manifest_hash: string;
  readonly roster_hash: string;
  readonly dispute_root: string;
  readonly transcript_root: string;
  readonly outcome_hash: string;
  readonly source_digest_hex: string;
  readonly revision: string;
  readonly next_tick: number;
  readonly terminal_tick: number;
  readonly winner_slots: readonly number[];
  readonly payout_policy: "no_payout" | "equal_winners_or_refund";
  readonly asset_definition: string;
  readonly stake: string;
  readonly payout_scale: number;
  readonly liability: string;
  readonly entrants: readonly { readonly account: string; readonly amount: string }[];
}
export interface StockSettlementReviewV1 {
  readonly operation: "SettleStockSessionV1";
  readonly networkId: string;
  readonly networkPrefix: number;
  readonly applicationId: string;
  readonly profileId: string;
  readonly sessionId: string;
  readonly revision: string;
  readonly sourceDigestHex: string;
  readonly manifestHash: string;
  readonly rosterHash: string;
  readonly transcriptRoot: string;
  readonly disputeRoot: string;
  readonly outcomeHash: string;
  readonly terminalTick: number;
  readonly acceptedThroughTick: number;
  readonly payoutPolicy: StockVerificationReceiptV1["payout_policy"];
  readonly assetDefinitionId: string;
  readonly payoutScale: number;
  readonly stake: string;
  readonly pool: string;
  readonly refund: boolean;
  readonly entrants: readonly {
    readonly slot: number;
    readonly account: string;
    readonly winner: boolean;
    readonly amount: string;
  }[];
  readonly authority: string;
  readonly signatureAlgorithm: "ml-dsa";
  readonly maxFee: string;
  /** Present only when a sponsor program pays instead of `authority`. */
  readonly feeSponsor?: StockFeeSponsorV1;
  readonly feeAssetDefinitionId: string;
  readonly creationTimeMs: string;
  readonly expiresAtMs: string;
  readonly payloadHashHex: string;
  readonly payloadByteLength: number;
}

type AsyncOrSync<T> = T | Promise<T>;
/** Trusted wallet dependencies. Never accept these functions from a signing request. */
export interface StockSettlementVerifierV1 {
  /** Read current, independently authenticated, finalized ReplayGameSessionV1 Norito bytes. */
  readFinalizedSession: (lookup: { readonly networkId: string; readonly sessionId: string }) => AsyncOrSync<Uint8Array>;
  /** Run the compiled Stock verifier over all three canonical archives. */
  verifySettlement: (input: StockVerificationInputV1) => AsyncOrSync<StockVerificationReceiptV1>;
  /** Synchronous check of this exact request, connection, network and currently selected account. */
  isCurrent: () => boolean;
}
export interface StockSettlementWalletV1 extends StockSettlementVerifierV1 {
  confirm: (review: StockSettlementReviewV1) => AsyncOrSync<boolean>;
  signTransactionHash: (request: {
    readonly review: StockSettlementReviewV1;
    readonly payloadHash: Uint8Array;
  }) => AsyncOrSync<Uint8Array>;
}
/** Node bridge to the installed native Stock verifier. */
export function verifyNativeStockSettlementV1(input: StockVerificationInputV1): StockVerificationReceiptV1;
export function reviewStockSettlementV1(
  payloadBytes: Uint8Array,
  pins: StockSettlementPinsV1,
  wallet: StockSettlementVerifierV1,
): Promise<StockSettlementReviewV1>;
export function approveStockSettlementV1(
  payloadBytes: Uint8Array,
  pins: StockSettlementPinsV1,
  wallet: StockSettlementWalletV1,
): Promise<BrowserFinalizedSignedTransaction & {
  readonly signature: Uint8Array;
  readonly review: StockSettlementReviewV1;
}>;
/** Built-in consent dialog for the isolated, trusted wallet renderer. */
export function approveStockSettlementInWalletV1(
  payloadBytes: Uint8Array,
  pins: StockSettlementPinsV1,
  wallet: Omit<StockSettlementWalletV1, "confirm"> & { readonly signal?: AbortSignal },
): ReturnType<typeof approveStockSettlementV1>;

/** Wallet-selected unpaid amount and its exact finalized revision. */
export interface StockClaimPinsV1 extends StockSettlementPinsV1 {
  readonly slot: number;
  readonly owner: string;
  readonly payoutIdentity?: NativeAccountIdentity;
  readonly revision: string;
  readonly amount: string;
}
export interface StockClaimVerificationInputV1 {
  readonly sessionRecordBytes: Uint8Array;
  readonly networkPrefix: number;
  readonly slot: number;
}
export interface StockClaimReceiptV1 {
  readonly verified: true;
  readonly network_id: string;
  readonly application_id: string;
  readonly profile_id: string;
  readonly session_id: string;
  readonly source_digest_hex: string;
  readonly revision: string;
  readonly terminal_height: string;
  readonly asset_definition: string;
  readonly payout_scale: number;
  readonly liability: string;
  readonly slot: number;
  readonly owner: string;
  readonly award: string;
  readonly remaining: string;
}
export interface StockClaimReviewV1 extends Pick<StockSettlementReviewV1,
  "networkId" | "networkPrefix" | "applicationId" | "profileId" | "sessionId" | "revision" |
  "sourceDigestHex" | "assetDefinitionId" | "payoutScale" | "authority" | "signatureAlgorithm" |
  "maxFee" | "feeSponsor" | "feeAssetDefinitionId" | "creationTimeMs" | "expiresAtMs" | "payloadHashHex" | "payloadByteLength"> {
  readonly operation: "ClaimGamePayoutV1";
  readonly terminalHeight: string;
  readonly liability: string;
  readonly slot: number;
  readonly owner: string;
  readonly amount: string;
  readonly award: string;
}
export interface StockClaimVerifierV1 extends Pick<StockSettlementVerifierV1, "readFinalizedSession" | "isCurrent"> {
  verifyClaim: (input: StockClaimVerificationInputV1) => AsyncOrSync<StockClaimReceiptV1>;
}
export interface StockClaimWalletV1 extends StockClaimVerifierV1 {
  confirm: (review: StockClaimReviewV1) => AsyncOrSync<boolean>;
  signTransactionHash: (request: {
    readonly review: StockClaimReviewV1;
    readonly payloadHash: Uint8Array;
  }) => AsyncOrSync<Uint8Array>;
}
/** Inspect a settled record with the native Stock verifier. */
export function verifyNativeStockClaimV1(input: StockClaimVerificationInputV1): StockClaimReceiptV1;
export function reviewStockClaimV1(
  payloadBytes: Uint8Array,
  pins: StockClaimPinsV1,
  wallet: StockClaimVerifierV1,
): Promise<StockClaimReviewV1>;
export function approveStockClaimV1(
  payloadBytes: Uint8Array,
  pins: StockClaimPinsV1,
  wallet: StockClaimWalletV1,
): Promise<BrowserFinalizedSignedTransaction & {
  readonly signature: Uint8Array;
  readonly review: StockClaimReviewV1;
}>;
export function approveStockClaimInWalletV1(
  payloadBytes: Uint8Array,
  pins: StockClaimPinsV1,
  wallet: Omit<StockClaimWalletV1, "confirm"> & { readonly signal?: AbortSignal },
): ReturnType<typeof approveStockClaimV1>;

/** A full PQ lineage position retained by the wallet across independent reads. */
export interface StockPositionV1 {
  readonly height: string;
  readonly digestHex: string;
}
/** Native Global quorum, State membership and Stock witness verification.
 * Policy bytes are wallet-provisioned. Only evidenceBytes come from a mirror.
 * The wallet is responsible for freshness and durable position storage.
 */
export function verifyNativeStockFinalityV1(input: {
  readonly networkId: NetworkId;
  readonly networkPrefix: number;
  readonly sessionId: string;
  readonly policyBytes: Uint8Array;
  readonly evidenceBytes: Uint8Array;
  readonly previous?: StockPositionV1;
}): {
  readonly position: StockPositionV1;
  readonly creationTimeMs: string;
  readonly sessionRecordBytes: Uint8Array;
};

/** The evidence must end at the signed transaction's execution height.
 * Retain both the approval evidence and the locally calculated transaction hash.
 */
export function verifyNativeStockReceiptV1(input:
  Parameters<typeof verifyNativeStockFinalityV1>[0] & {
    readonly previous: StockPositionV1;
    readonly approvedEvidenceBytes: Uint8Array;
    readonly transactionHashHex: string;
  }
): ReturnType<typeof verifyNativeStockFinalityV1>;

/** Verify the wallet-selected transaction in the first block with the new lobby. */
export function verifyNativeStockOpenReceiptV1(input:
  Parameters<typeof verifyNativeStockFinalityV1>[0] & { readonly transactionHashHex: string }
): ReturnType<typeof verifyNativeStockFinalityV1>;

/** Process-local verification state. An empty reader or genesis alone cannot authorize a review. */
export interface StockHistoryReaderV1 {
  /** Inclusive local witness interval, independent of current replay progress. */
  readonly firstHeight: string;
  readonly lastHeight: string;
  readonly height: string;
  /** Accept 1–256 contiguous decisions in a bounded frame, never beyond through. */
  advance(input: { readonly pageBytes: Uint8Array; readonly through: string }): string;
  review(input: {
    readonly observationBytes: Uint8Array;
    readonly sessionId: string;
  }): ReturnType<typeof verifyNativeStockFinalityV1>;
  receipt(input: {
    readonly observationBytes: Uint8Array;
    readonly sessionId: string;
    readonly transactionHashHex: string;
    readonly opening: boolean;
  }): ReturnType<typeof verifyNativeStockFinalityV1>;
  /** Isolate speculative reads, including any pending review. */
  fork(): StockHistoryReaderV1;
  clearReview(): void;
}

/** Start at pinned genesis. A supplied position must be reproduced by the verified history. */
export function createNativeStockHistoryV1(input: {
  readonly policyBytes: Uint8Array;
  readonly networkId: NetworkId;
  readonly networkPrefix: number;
  readonly previous?: StockPositionV1;
}): StockHistoryReaderV1;

/** Repack a bounded offline archive. All returned frames still require verification. */
export function splitNativeStockEvidenceV1(evidenceBytes: Uint8Array, maxDecisions: number): {
  readonly pages: readonly Uint8Array[];
  readonly observationBytes: Uint8Array;
  readonly height: string;
};

/** Decode a single fee-bound entry instruction. Wallet policy must approve all returned terms. */
export function inspectStockEntryPayloadV1(
  signable: import("./transaction-codec.js").ValidatedBrowserTransactionSignable,
  assetDefinitionId: string, maxAmount: string,
  operation: "OpenGameSessionV1" | "JoinGameSessionV1" | "StartGameSessionV1" | StockRecoveryOperationV1,
): { body: unknown; creationTimeMs: bigint; ttlMs: bigint | null };

/** Validate and project a paid public lobby or initial playing state. Does not establish finality. */
export function inspectNativeStockLobbyV1(sessionRecordBytes: Uint8Array, networkPrefix: number): {
  readonly networkId: string;
  readonly sessionId: string;
  readonly manifestHash: string;
  readonly manifest: import("./game.js").GameManifestV1;
  readonly assetDefinitionId: string;
  readonly stake: string;
  readonly revision: string;
  readonly deadlineHeight: string;
  readonly phase: "lobby" | "playing";
  readonly entrants: ReadonlyArray<{ readonly account: string; readonly inputKeyHex: string; readonly car: number }>;
};

export type StockRecoveryOperationV1 = "CommitStockCheckpointV1" | "ChallengeGameSessionV1" | "ExpireGameSessionV1"
  | "CommitGameInputsV1" | "RevealGameInputsV1" | "AdvanceGameDeadlineV1";

/**
 * Verify an exact recovery instruction against the authenticated source and height.
 * A checkpoint replays the complete signed controls and checks every driver's
 * ML-DSA-65 signature. Its `certificate` states what the drivers agreed.
 */
export function inspectNativeStockRecoveryV1(
  sessionRecordBytes: Uint8Array, operation: StockRecoveryOperationV1, instructionBytes: Uint8Array,
  height: string, networkPrefix: number,
): Omit<ReturnType<typeof inspectNativeStockLobbyV1>, "phase"> & {
  readonly phase: "lobby" | "playing" | "selecting_checkpoint" | "forced_commit" | "forced_reveal";
  readonly epoch: string;
  readonly nextTick: number;
  readonly missingSlots: readonly number[];
  /** Present only for a checkpoint. Winners are empty until `terminal` is true. */
  readonly certificate: {
    readonly tick: number;
    readonly terminal: boolean;
    readonly winnerSlots: readonly number[];
  } | null;
};
