import type { NexusTransactionCodec } from "./nexus-app.js";
import type { NetworkId } from "./index.js";

/** Native original readers require independent network and signer selections. */
export interface InstitutionalOriginalReadConstraintsV1 {
  networkId: NetworkId;
  networkPrefix: number;
  signingPublicKey: BrowserTransactionBytes | string;
  /** Exact canonical native terms frame, required for maker and checker. */
  termsNativeBytes: BrowserTransactionBytes;
}

/** Binary identity fields require a separate join to canonical literal intent. */
export interface InstitutionalTermsArchiveViewV1 {
  readonly schemaVersion: number;
  readonly networkIdHex: string;
  readonly selectorDefinitionIdHex: string;
  readonly selectorHashHex: string;
  readonly executionExpectationArchiveHex: string;
  readonly payerAccountArchiveHex: string;
  readonly multisigSpecHashHex: string;
  readonly sourceAssetArchiveHex: string;
  readonly destinationAccountArchiveHex: string;
  readonly principalMinorUnits: string;
  readonly feeSourceAssetArchiveHex: string;
  readonly feeDestinationAssetArchiveHex: string;
  readonly pricingPolicyHashHex: string;
  readonly pricingPolicyRevision: string;
  readonly billingMonthStartMs: string;
  readonly feeMinorUnits: string;
  readonly expiresAtMs: string;
}

export interface InstitutionalOriginalViewV1 {
  /** Detached copy of the exact original; never a reconstructed transaction. */
  readonly payloadBytes: Uint8Array;
  readonly networkIdHex: string;
  readonly authorityAccountArchiveHex: string;
  readonly authorityPublicKeyHex: string;
  readonly creationTimeMs: string;
  readonly ttlMs: string;
  readonly expiresAtMs: string;
  readonly transactionNonce: string;
  readonly operation: Readonly<{
    kind: "propose";
    proposalNonceHex: string;
    terms: InstitutionalTermsArchiveViewV1;
    termsArchiveHex: string;
    termsHashHex: string;
  } | {
    kind: "approve";
    payerAccountArchiveHex: string;
    proposalIdHex: string;
    termsHashHex: string;
    terms: InstitutionalTermsArchiveViewV1;
    termsArchiveHex: string;
  }>;
  readonly executionFee: Readonly<{
    payer: Readonly<{ kind: "authority"; accountArchiveHex: string } | {
      kind: "sponsor"; programArchiveHex: string; programRevision: string;
    }>;
    chargeLimits: readonly Readonly<{
      kind: "nexus" | "pipeline_gas";
      assetDefinitionUuidHex: string;
      maxAmount: string;
    }>[];
    gasLimit: string | null;
  }>;
  readonly feePaymentArchiveHex: string;
  readonly signingMessageHex: string;
  readonly pipelineHashHex: string;
}

/** Structural native-byte admission only, never quote, intent or financial authority. */
export function inspectInstitutionalTransactionOriginalV1(
  payloadBytes: BrowserTransactionBytes,
  constraints: InstitutionalOriginalReadConstraintsV1,
): InstitutionalOriginalViewV1;

/** Verify strict Ed25519 signature and exact retained payload in canonical NRT0. */
export function inspectInstitutionalSignedOriginalV1(
  signedNativeBytes: BrowserTransactionBytes,
  retainedPayloadBytes: BrowserTransactionBytes,
  constraints: InstitutionalOriginalReadConstraintsV1,
): InstitutionalOriginalViewV1 & Readonly<{ signedNativeBytes: Uint8Array; signatureValid: true }>;


/** Exact native target selected independently of the untrusted wrapper. */
export interface InstitutionalCancellationWrapperConstraintsV1 {
  networkId: NetworkId;
  payerAccountArchiveHex: string;
  proposalIdHex: string;
  termsHashHex: string;
  cancellationProposalIdHex: string;
}

export interface InstitutionalCancellationTargetViewV1 {
  readonly payerAccountArchiveHex: string;
  readonly proposalIdHex: string;
  readonly termsHashHex: string;
  readonly instructionArchiveHex: string;
}

export interface InstitutionalCancellationWrapperViewV1 {
  readonly status: "structural-only";
  readonly nativeBytes: Uint8Array;
  readonly networkIdHex: string;
  readonly proposalNonceHex: string;
  readonly proposalIdHex: string;
  readonly transactionTtlMs: string | null;
  readonly proposedAtMs: string;
  readonly expiresAtMs: string;
  readonly instructionsArchiveHex: string;
  readonly target: InstitutionalCancellationTargetViewV1;
  readonly approvals: readonly Readonly<{ accountArchiveHex: string; publicKeyHex: string }>[];
  readonly unresolvedNativeJoins: readonly string[];
}

export type InstitutionalCancellationReadConstraintsV1 =
  InstitutionalCancellationWrapperConstraintsV1 & {
    networkPrefix: number;
    signingPublicKey: BrowserTransactionBytes | string;
    /** Reviewed canonical payer literal; equality to native archive remains unresolved. */
    payerAccountId: string;
    /** Selected fingerprint; native vector fingerprint derivation remains unresolved. */
    instructionsHashHex: string;
  } & ({
    operation: "cancel_propose";
    wrapperNonceHex: string;
    cancellationNativeBytes?: never;
  } | {
    operation: "cancel_approve";
    cancellationNativeBytes: BrowserTransactionBytes;
    wrapperNonceHex?: never;
  });

export interface InstitutionalCancellationOriginalViewV1
  extends Omit<InstitutionalOriginalViewV1, "operation"> {
  readonly status: "structural-only";
  readonly operation: Readonly<{
    kind: "cancel_propose";
    payerAccountId: string;
    proposalNonceHex: string;
    transactionTtlMs: string;
    target: InstitutionalCancellationTargetViewV1;
    /** Caller expectation only, not a derived commitment. */
    expectedCancellationProposalIdHex: string;
    /** Caller expectation only, not a derived commitment. */
    expectedInstructionsHashHex: string;
  } | {
    kind: "cancel_approve";
    payerAccountId: string;
    cancellationProposalIdHex: string;
    instructionsHashHex: string;
    wrapper: InstitutionalCancellationWrapperViewV1;
  }>;
  readonly unresolvedNativeJoins: readonly string[];
}

/** Canonical retained native quorum wrapper; structural evidence, not quorum authority. */
export function inspectInstitutionalCancellationWrapperV1(
  nativeBytes: BrowserTransactionBytes,
  constraints: InstitutionalCancellationWrapperConstraintsV1,
): InstitutionalCancellationWrapperViewV1;

/** Explicit custom cancellation original; never falls back to member Cancel. */
export function inspectInstitutionalCancellationTransactionOriginalV1(
  payloadBytes: BrowserTransactionBytes,
  constraints: InstitutionalCancellationReadConstraintsV1,
): InstitutionalCancellationOriginalViewV1;

/** Verify canonical NRT0, exact retained cancellation payload, and selected Ed25519 signer. */
export function inspectInstitutionalCancellationSignedOriginalV1(
  signedNativeBytes: BrowserTransactionBytes,
  retainedPayloadBytes: BrowserTransactionBytes,
  constraints: InstitutionalCancellationReadConstraintsV1,
): InstitutionalCancellationOriginalViewV1 & Readonly<{ signedNativeBytes: Uint8Array; signatureValid: true }>;

/** Browser-safe structural view of the runtime KotodamaQuantity class. */
export interface BrowserKotodamaQuantity {
  readonly mantissa: bigint;
  readonly scale: number;
  toString(): string;
}

export type BrowserTransactionBytes =
  | Uint8Array
  | ArrayBuffer
  | ArrayBufferView;

export type BrowserTransactionUnsigned = bigint | number | string;

export type BrowserFeeChargeKind = "nexus" | "pipelineGas";

export interface BrowserFeeChargeLimit {
  kind: BrowserFeeChargeKind;
  assetDefinitionId: string;
  /** Positive canonical decimal maximum authorized by the signer. */
  maxAmount: BrowserKotodamaQuantity | bigint | string;
}

export type BrowserFeePayment =
  | {
      payer: "authority";
      chargeLimits: readonly BrowserFeeChargeLimit[];
      gasLimit?: BrowserTransactionUnsigned | null;
    }
  | {
      payer: "sponsor";
      programId: string;
      programRevision: BrowserTransactionUnsigned;
      chargeLimits: readonly BrowserFeeChargeLimit[];
      gasLimit?: BrowserTransactionUnsigned | null;
    };

/** `number` leaves must be safe integers; encode decimals as strings. */
export type BrowserTransactionMetadataValue =
  | null
  | boolean
  | number
  | string
  | readonly BrowserTransactionMetadataValue[]
  | { readonly [key: string]: BrowserTransactionMetadataValue };

export interface BrowserTransferInput {
  networkId: NetworkId;
  chain?: never;
  chainId?: never;
  chain_id?: never;
  authority: string;
  sourceAssetHoldingId?: string;
  sourceAssetId?: string;
  /** Positive canonical decimal, scale <= 28, and value <= 2^511 - 1. */
  quantity: BrowserKotodamaQuantity | bigint | string;
  destinationAccountId: string;
  /** Required signature-bound fee payer, charge maxima, and gas bound. */
  feePayment: BrowserFeePayment;
  metadata?: string | { readonly [key: string]: BrowserTransactionMetadataValue } | null;
  creationTimeMs?: BrowserTransactionUnsigned;
  ttlMs?: BrowserTransactionUnsigned | null;
  nonce?: BrowserTransactionUnsigned | null;
  /** Required caller-selected I105 deployment prefix (u16). */
  networkPrefix: number;
}

export interface BrowserInstructionTransactionInput {
  networkId: NetworkId;
  chain?: never;
  chainId?: never;
  chain_id?: never;
  authority: string;
  instructions: readonly object[];
  /** Required signature-bound fee payer, charge maxima, and gas bound. */
  feePayment: BrowserFeePayment;
  metadata?: string | { readonly [key: string]: BrowserTransactionMetadataValue } | null;
  creationTimeMs?: BrowserTransactionUnsigned;
  ttlMs?: BrowserTransactionUnsigned | null;
  nonce?: BrowserTransactionUnsigned | null;
  /** Required caller-selected I105 deployment prefix (u16). */
  networkPrefix: number;
}

export type BrowserExecutableBatchEntry =
  | {
      kind: "instruction";
      instruction: object;
    }
  | {
      kind: "contractCall";
      contractAddress: string;
      /** Exact marked 32-byte Iroha code hash. */
      expectedCodeHash: BrowserTransactionBytes | string;
      entrypoint: string;
      /** Canonical schema-bound argument-record bytes; maximum 1 MiB. */
      arguments?: BrowserTransactionBytes | null;
    };

export interface BrowserExecutableBatchInput {
  networkId: NetworkId;
  chain?: never;
  chainId?: never;
  chain_id?: never;
  authority: string;
  entries: readonly BrowserExecutableBatchEntry[];
  /** Must include `gasLimit` when any entry is a contract call. */
  feePayment: BrowserFeePayment;
  metadata?: string | { readonly [key: string]: BrowserTransactionMetadataValue } | null;
  creationTimeMs?: BrowserTransactionUnsigned;
  ttlMs?: BrowserTransactionUnsigned | null;
  nonce?: BrowserTransactionUnsigned | null;
  /** Required caller-selected I105 deployment prefix (u16). */
  networkPrefix: number;
}

export interface BrowserTransactionSignable {
  /** Application-pinned exact NetworkId expected in payloadBytes. */
  networkId: NetworkId;
  networkPrefix: number;
  payloadBytes: BrowserTransactionBytes;
  payloadHashHex?: string;
  authority: string;
  signingPublicKey?: BrowserTransactionBytes | string;
  signatureAlgorithm?: "ed25519" | 0;
}

export interface BrowserTransactionSignableConstraints {
  networkId?: NetworkId | null;
  networkPrefix?: number;
  authority?: string | null;
  signingPublicKey?: BrowserTransactionBytes | string | null;
}

export interface ValidatedBrowserTransactionSignable {
  networkId: NetworkId;
  networkPrefix: number;
  payloadBytes: Uint8Array;
  payloadHashHex: string;
  authority: string;
  signingPublicKey: Uint8Array;
  signatureAlgorithm: "ed25519";
}

export interface BrowserTransactionSignatureObject {
  algorithm?: "ed25519" | 0;
  alg?: "ed25519" | 0;
  signature?: BrowserTransactionBytes | string;
  bytes?: BrowserTransactionBytes | string;
  payload?: BrowserTransactionBytes | string;
}

export type BrowserTransactionSignature =
  | BrowserTransactionBytes
  | BrowserTransactionSignatureObject;

export interface BrowserFinalizedSignedTransaction {
  signedTransaction: Uint8Array;
  hash: Uint8Array;
  hashHex: string;
}

export class BrowserTransactionCodecError extends TypeError {
  readonly code: string;
}

export function buildBrowserTransferPayload(input: BrowserTransferInput): Uint8Array;

export function buildBrowserInstructionTransactionPayload(
  input: BrowserInstructionTransactionInput,
): Uint8Array;

export function buildBrowserVerifyingKeyTransactionPayload(
  input: BrowserInstructionTransactionInput,
  operation: "register" | "update",
): Uint8Array;

export function decodeCanonicalVerifyingKeyTransactionPayload(
  payloadBytes: BrowserTransactionBytes,
  constraints: {
    expectedNetworkId: NetworkId;
    expectedAuthority: string;
    networkPrefix: number;
    operation: "register" | "update";
  },
): {
  id: { backend: string; name: string };
  record: Record<string, unknown>;
};

export function buildBrowserExecutableBatchPayload(
  input: BrowserExecutableBatchInput,
): Uint8Array;

export function browserTransactionPayloadHashHex(
  payloadBytes: BrowserTransactionBytes,
  networkPrefix: number,
): string;

export function validateBrowserTransferSignable(
  signable: BrowserTransactionSignable,
  constraints?: BrowserTransactionSignableConstraints,
): Readonly<ValidatedBrowserTransactionSignable>;

export function validateBrowserInstructionTransactionSignable(
  signable: BrowserTransactionSignable,
  constraints?: BrowserTransactionSignableConstraints,
): Readonly<ValidatedBrowserTransactionSignable>;

export function validateBrowserExecutableBatchSignable(
  signable: BrowserTransactionSignable,
  constraints?: BrowserTransactionSignableConstraints,
): Readonly<ValidatedBrowserTransactionSignable>;

export function finalizeBrowserSignedTransaction(
  signable: BrowserTransactionSignable,
  signature: BrowserTransactionSignature,
  signingPublicKey: BrowserTransactionBytes | string,
): BrowserFinalizedSignedTransaction;

export function finalizeBrowserInstructionTransaction(
  signable: BrowserTransactionSignable,
  signature: BrowserTransactionSignature,
  signingPublicKey: BrowserTransactionBytes | string,
): BrowserFinalizedSignedTransaction;

export function finalizeBrowserExecutableBatchTransaction(
  signable: BrowserTransactionSignable,
  signature: BrowserTransactionSignature,
  signingPublicKey: BrowserTransactionBytes | string,
): BrowserFinalizedSignedTransaction;

export function browserSignedTransactionHashHex(
  signedTransaction: BrowserTransactionBytes,
  networkPrefix: number,
): string;

export const browserTransactionCodec: Readonly<NexusTransactionCodec> & Readonly<{
  buildTransferPayload: typeof buildBrowserTransferPayload;
  buildInstructionPayload: typeof buildBrowserInstructionTransactionPayload;
  buildExecutableBatchPayload: typeof buildBrowserExecutableBatchPayload;
  payloadHashHex: typeof browserTransactionPayloadHashHex;
  finalizeSignedTransaction: typeof finalizeBrowserSignedTransaction;
  finalizeInstructionTransaction: typeof finalizeBrowserInstructionTransaction;
  finalizeExecutableBatchTransaction: typeof finalizeBrowserExecutableBatchTransaction;
  validateSignable: typeof validateBrowserTransferSignable;
  validateInstructionSignable: typeof validateBrowserInstructionTransactionSignable;
  validateExecutableBatchSignable: typeof validateBrowserExecutableBatchSignable;
}>;

/** Structural attachment codec only; transaction admission and proof verification are separate. */
export type AttachmentKindV1 = "Proof" | "KeyMaterial";
export type AttachmentRoleV1 = "ActionProof" | "VerifyingKey" | "LanePrivacyProof" | "ExecutionProof";
export type ActionRoleV1 = "ProofEffect" | "ProofVerification" | "Administrative" | "Effect";
export type ActionOperationV1 = { type: "NativeInstruction"; wireId: string } | { type: "TransactionProof" | "IvmProvedExecution" };
export type ActionAuthorityBindingV1 = { type: "TransactionAuthority" } | { type: "ContractSubject" | "Account"; accountId: string };
export type ActionInvocationBindingV1 = { type: "Transaction" } | { type: "Direct"; instructionIndex: number } | { type: "Contract"; rootIndex: number; callPath: number[] };
export interface AttachmentReferenceV1 {
  index: number;
  kind: AttachmentKindV1;
  role: AttachmentRoleV1;
  /** Exact byte count, bounded to 9 MiB. */
  length: number;
  contentHash: Uint8Array;
}
export interface ActionIntentV1 {
  actionIndex: number;
  operation: ActionOperationV1;
  role: ActionRoleV1;
  authority: ActionAuthorityBindingV1;
  invocation: ActionInvocationBindingV1;
  publicInputsDigest: Uint8Array;
  statementDigest: Uint8Array;
  attachments: AttachmentReferenceV1[];
}
export interface SignedAttachmentOccurrenceV1 {
  index: number;
  kind: AttachmentKindV1;
  length: number;
  contentHash: Uint8Array;
  bytes: Uint8Array;
}
export interface SignedAttachmentsV1 {
  actions: ActionIntentV1[];
  occurrences: SignedAttachmentOccurrenceV1[];
}
export const SIGNED_ATTACHMENT_LIMITS_V1: Readonly<{
  maxActions: 16; maxOccurrences: 16; maxOccurrenceBytes: 9437184;
  maxFrameBytes: 9502720; maxCallPath: 32; maxWireIdBytes: 128;
}>;
/** Exact canonical descriptor frame. Does not admit the enclosing transaction or verify a proof. */
export function encodeSignedAttachmentsV1(value: SignedAttachmentsV1): Uint8Array;
/** Structural validation plus independent output bytes. Account validation uses the authenticated SDK native runtime. */
export function decodeSignedAttachmentsV1(encoded: Uint8Array): SignedAttachmentsV1;
/** Padded standard-base64 string value used by canonical Norito JSON. */
export function signedAttachmentsToJsonV1(value: SignedAttachmentsV1): string;
export function signedAttachmentsFromJsonV1(value: string): SignedAttachmentsV1;
/** Statement derived from the supplied ordered intent; does not authenticate the supplied intent or proof. */
export function actionStatementDigestV1(action: ActionIntentV1, orderedIntentDigest: Uint8Array): Uint8Array;
/** Normalized descriptor frame for hashing only. It cannot be decoded as an admitted descriptor. */
export function signedAttachmentsIntentProjectionV1(value: SignedAttachmentsV1): Uint8Array;

/** Structurally complete carrier. This does not establish cryptographic proof validity. */
export interface ProofCarrierV1 {
  backend: string;
  proofBytes: Uint8Array;
  verifyingKey: { backend: string; name: string };
  verifyingKeyCommitment: Uint8Array | null;
  envelopeHash: Uint8Array | null;
  lanePrivacy: { commitmentId: number; leaf: Uint8Array; leafIndex: number; auditPath: Uint8Array[] } | null;
}
/** Complete canonical ProofAttachment, bounded by the signed occurrence limit. */
export declare function encodeProofCarrierV1(value: ProofCarrierV1): Uint8Array;
export declare function decodeProofCarrierV1(encoded: Uint8Array): ProofCarrierV1;
/** Exact proof-free metadata digest. Empty proof bytes are allowed for planning; generated envelope contents are omitted. Does not admit or verify a proof. */
export declare function proofCarrierPublicInputsDigestV1(value: ProofCarrierV1): Uint8Array;
/** Checks actual carrier metadata and statements against a caller-supplied intent.
 * Does not derive/validate transaction context, executable targets, or privacy normalization.
 */
export declare function inspectSignedAttachmentProofBindingsV1(
  descriptor: SignedAttachmentsV1,
  orderedIntentDigest: Uint8Array,
): Array<{ actionIndex: number; attachment: ProofCarrierV1 }>;

/** Canonical context derived and validated by the authenticated Rust payload decoder. */
export interface TransactionAttachmentContextV1 {
  payloadHash: Uint8Array;
  orderedIntentDigest: Uint8Array;
  orderedIntentProjection: Uint8Array;
  attachmentFrame: Uint8Array | null;
  statementDigests: Uint8Array[];
}
/** Validates attachment context against actual payload/network/authority, including Rust privacy normalization.
 * Does not verify proof/signature cryptography or establish runtime/state admission.
 */
export declare function inspectCanonicalTransactionAttachmentContextV1(
  payloadBytes: Uint8Array,
  expected: { networkId: Uint8Array; authority: string },
): TransactionAttachmentContextV1;

export interface InstitutionalCommitmentFramesV1 {
  institutionalOccurrenceFrame: BrowserTransactionBytes;
  cancellationOccurrenceFrame: BrowserTransactionBytes | null;
  cancellationInstructionsFrame: BrowserTransactionBytes | null;
}

export type InstitutionalCommitmentConstraintsV1 = {
  networkId: NetworkId;
  payerAccountArchiveHex: string;
  /** Take from the maker instruction or the retained original institutional proposal. */
  institutionalProposalNonceHex: string;
  institutionalProposalIdHex: string;
} & ({ operation: "propose" | "approve" } | ({
  termsHashHex: string;
  cancellationProposalNonceHex: string;
  cancellationProposalIdHex: string;
  instructionsHashHex: string;
} & ({ operation: "cancel_propose"; cancellationInstructionArchiveHex: string }
  | { operation: "cancel_approve"; cancellationInstructionsArchiveHex: string })));

/** Derive native occurrence IDs and the Cancel vector fingerprint from bounded originals. */
export function inspectInstitutionalCommitmentPreimagesV1(
  frames: InstitutionalCommitmentFramesV1,
  constraints: InstitutionalCommitmentConstraintsV1,
): Readonly<{
  status: "structural-only";
  operation: InstitutionalCommitmentConstraintsV1["operation"];
  networkIdHex: string;
  payerAccountArchiveHex: string;
  institutionalProposalNonceHex: string;
  institutionalProposalIdHex: string;
  cancellationProposalNonceHex: string | null;
  cancellationProposalIdHex: string | null;
  instructionsHashHex: string | null;
}>;

/** A structurally verified pending native original. Current registration,
 * occurrence derivation, signing permission and finality require separate checks. */
export interface InstitutionalRetainedPendingProposalV1 {
  readonly status: "pending";
  readonly proposalIdHex: string;
  readonly proposalNonceHex: string;
  readonly termsHashHex: string;
  readonly terms: InstitutionalTermsArchiveViewV1;
  readonly originalSpec: Readonly<{
    signatories: ReadonlyArray<Readonly<{publicKeyHex: string; weight: number}>>;
    quorum: number;
    transactionTtlMs: string;
  }>;
  readonly proposerPublicKeyHex: string;
  readonly proposalTransactionHashHex: string;
  readonly proposedAtMs: string;
  readonly proposalExpiresAtMs: string;
  readonly approvals: readonly string[];
}

/** Read a canonical retained proposal and separately framed native terms.
 * Use the returned original nonce/payer with inspectInstitutionalCommitmentPreimagesV1. */
export function inspectInstitutionalRetainedPendingProposalV1(
  nativeBytes: BrowserTransactionBytes,
  constraints: Readonly<{networkId: NetworkId; termsNativeBytes: BrowserTransactionBytes; proposalIdHex: string; termsHashHex: string}>,
): InstitutionalRetainedPendingProposalV1;

/** Produce canonical native custody bytes for this original and strict Ed25519 signature. */
export function finalizeInstitutionalSignedOriginalV1(
  payloadBytes: BrowserTransactionBytes,
  signature: BrowserTransactionBytes,
  constraints: InstitutionalOriginalReadConstraintsV1,
): ReturnType<typeof inspectInstitutionalSignedOriginalV1>;

/** Produce canonical native custody bytes for this original and strict Ed25519 signature. */
export function finalizeInstitutionalCancellationSignedOriginalV1(
  payloadBytes: BrowserTransactionBytes,
  signature: BrowserTransactionBytes,
  constraints: InstitutionalCancellationReadConstraintsV1,
): ReturnType<typeof inspectInstitutionalCancellationSignedOriginalV1>;
