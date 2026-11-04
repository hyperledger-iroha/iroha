import {
  type ValidationFeeVerifiedPageV2,
  type ValidationFeeCurrentPolicyProofPageV2,
  type ValidationFeePolicyProofCatchUpV2,
  type ValidationFeeVerifiedCurrentPolicyV1,
  type ValidationFeeCheckpointV1,
  type ValidationFeeLedgerBindingV1,
  encodeValidationFeeCurrentPolicyProofRequestV2,
  verifyValidationFeeCurrentPolicyProofV2,
  VALIDATION_FEE_REQUIRED_BRIDGE_ABI_VERSION,
  VALIDATION_FEE_VERIFIED_PAGE_MAX_JSON_BYTES,
  PRIVACY_REQUIRED_BRIDGE_ABI_VERSION,
  ToriiClient,
} from "../../../index.js";

declare const binding: ValidationFeeLedgerBindingV1;
declare const checkpoint: ValidationFeeCheckpointV1;
declare const proof: Buffer;
const encoded: Buffer = encodeValidationFeeCurrentPolicyProofRequestV2(checkpoint);
const result: ValidationFeeVerifiedPageV2 = verifyValidationFeeCurrentPolicyProofV2(proof, binding, checkpoint, 753);
const pageAbi: 34 = VALIDATION_FEE_REQUIRED_BRIDGE_ABI_VERSION;
const privacyAbi: 34 = PRIVACY_REQUIRED_BRIDGE_ABI_VERSION;
const coordinate: string = result.page.evaluated_block_height;
const promoted: Buffer = result.promotedCheckpoint.checkpointNorito;
// @ts-expect-error A progress page may have no policy projection.
const unguarded: ValidationFeeVerifiedCurrentPolicyV1 | null = result.page.projection.current_policy;
if (result.page.projection !== null) {
  const height: bigint = result.page.projection.evaluated_block_height;
  const policy: Readonly<ValidationFeeVerifiedCurrentPolicyV1> | null = result.page.projection.current_policy;
  const protocol = result.page.projection.institutional_protocol;
  if (protocol.kind === "selected") {
    const window: "86400000" = protocol.max_approval_window_ms;
    const accounts: readonly string[] = protocol.institutional_multisig_accounts;
    void [window, accounts];
    // @ts-expect-error Native sequence is immutable.
    protocol.institutional_multisig_accounts.push("other");
  }
  void [height, policy];
}
// @ts-expect-error Page coordinates are immutable.
result.page.evaluated_block_height = "42";
// @ts-expect-error V1 projection aliases are retired.
type OldProjection = import("../../../index.js").ValidationFeeVerifiedPolicyProjectionV1;
// @ts-expect-error V1 proof API is retired.
type OldVerify = typeof import("../../../index.js").verifyValidationFeeCurrentPolicyProofV1;
type PageCall = Awaited<ReturnType<ToriiClient["getValidationFeeCurrentPolicyProofPage"]>>;
type CatchUpCall = Awaited<ReturnType<ToriiClient["catchUpValidationFeeCurrentPolicyProof"]>>;
declare const pageCall: PageCall;
declare const caughtUp: CatchUpCall;
const typedPage: ValidationFeeCurrentPolicyProofPageV2 = pageCall;
const typedCatchUp: ValidationFeePolicyProofCatchUpV2 = caughtUp;
void [encoded, pageAbi, privacyAbi, coordinate, promoted, typedPage, typedCatchUp];

const pageJsonLimit: 4194304 = VALIDATION_FEE_VERIFIED_PAGE_MAX_JSON_BYTES;
void pageJsonLimit;
