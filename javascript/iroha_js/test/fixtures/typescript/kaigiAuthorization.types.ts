import {
  buildKaigiAuthorizationProofV1,
  NetworkId,
  type KaigiAuthorizationProofOptionsV1,
  type KaigiAuthorizationProofV1,
} from "../../../index.js";
import { buildKaigiAuthorizationProofV1 as cryptoBuilder } from "../../../crypto.js";

const options: KaigiAuthorizationProofOptionsV1 = {
  networkId: NetworkId.fromBytes(new Uint8Array(32)),
  callId: { domainId: "wonderland.sora", callName: "weekly-sync" },
  hostId: "canonical-original-host",
  subjectId: "canonical-original-participant",
  participationSequence: 18446744073709551615n,
  action: "leave",
  activeCommitment: new Uint8Array(32),
  blinding: new Uint8Array(32),
};
const proof: KaigiAuthorizationProofV1 = buildKaigiAuthorizationProofV1(options);
const subpathProof: KaigiAuthorizationProofV1 = cryptoBuilder(options);
const outputs: Uint8Array[] = [proof.commitment, proof.nullifier, proof.authorization,
  proof.preRosterRoot, proof.proof, subpathProof.proof];
void outputs;
const {activeCommitment: stored, ...common} = options;
buildKaigiAuthorizationProofV1({...common, action: "join"});
buildKaigiAuthorizationProofV1({...common, action: "hostEnd", preRosterRoot: stored, hostCommitment: stored});
// @ts-expect-error Host end needs the stored host commitment.
buildKaigiAuthorizationProofV1({...common, action: "hostEnd", preRosterRoot: stored});
// @ts-expect-error Host creation stores the commitment and never takes one.
buildKaigiAuthorizationProofV1({...common, action: "hostCreate", preRosterRoot: stored, hostCommitment: stored});
// @ts-expect-error Join never takes a global roster root.
buildKaigiAuthorizationProofV1({...common, action: "join", preRosterRoot: stored});
// @ts-expect-error Leave needs the exact stored commitment.
buildKaigiAuthorizationProofV1({...common, action: "leave"});

buildKaigiAuthorizationProofV1({ ...options,
  // @ts-expect-error JavaScript numbers do not preserve an exact u64.
  participationSequence: 1,
});
buildKaigiAuthorizationProofV1({ ...options,
  // @ts-expect-error NetworkId is a typed, validated network binding.
  networkId: new Uint8Array(32),
});
buildKaigiAuthorizationProofV1({ ...options,
  // @ts-expect-error The four actions form a closed vocabulary.
  action: "Join",
});
buildKaigiAuthorizationProofV1({ ...options,
  // @ts-expect-error Secret seeds are not authorization witnesses.
  seed: "old seed",
});
buildKaigiAuthorizationProofV1({ ...options,
  // @ts-expect-error The consumed blinding must be mutable bytes.
  blinding: "01".repeat(32),
});
// @ts-expect-error The retired roster builder is absent.
type RemovedBuilder = typeof import("../../../index.js").buildKaigiRosterJoinProof;
// @ts-expect-error The retired roster proof result is absent.
type RemovedProof = import("../../../index.js").KaigiRosterJoinProof;

const commitment = { commitment: proof.commitment };
const nullifier = { digest: proof.nullifier };
const leave: import("../../../index.js").LeaveKaigiInput = {
  callId: { domainId: "wonderland.sora", callName: "weekly-sync" },
  participant: "canonical-current-signer", commitment, nullifier,
  rosterRoot: proof.preRosterRoot, proof: proof.proof,
};
void leave;
const retiredHint: import("../../../index.js").KaigiParticipantCommitmentInput = {
  commitment: proof.commitment,
  // @ts-expect-error Even null retired hint fields are absent from final V1.
  aliasTag: null,
};
const retiredTimestamp: import("../../../index.js").KaigiParticipantNullifierInput = {
  digest: proof.nullifier,
  // @ts-expect-error Issuance-time hints are absent from final V1.
  issuedAtMs: 0,
};
void [retiredHint, retiredTimestamp];

const usageOptions: import("../../../index.js").KaigiUsageProofOptionsV1 = {
  networkId: options.networkId, callId: options.callId, hostId: options.hostId,
  preRosterRoot: new Uint8Array(32), segmentIndex: 0xffffffff,
  durationMs: 18446744073709551615n, billedGas: 18446744073709551615n,
  hostCommitment: proof.commitment, blinding: new Uint8Array(32),
};
const {buildKaigiUsageProofV1} = await import("../../../index.js");
const usage: import("../../../index.js").KaigiUsageProofV1 = buildKaigiUsageProofV1(usageOptions);
const usageFromCrypto = (await import("../../../crypto.js")).buildKaigiUsageProofV1(usageOptions);
const usageOutputs: Uint8Array[] = [usage.hostCommitment, usage.usageCommitment, usage.preRosterRoot, usage.proof, usageFromCrypto.proof];
void usageOutputs;
buildKaigiUsageProofV1({...usageOptions,
  // @ts-expect-error Exact u64 metrics require bigint.
  durationMs: 1,
});
buildKaigiUsageProofV1({...usageOptions,
  // @ts-expect-error Exact u64 metrics require bigint.
  billedGas: 1,
});
buildKaigiUsageProofV1({...usageOptions,
  // @ts-expect-error u32 segment uses an exact integer number.
  segmentIndex: 1n,
});
buildKaigiUsageProofV1({...usageOptions,
  // @ts-expect-error Host commitment uses raw field bytes.
  hostCommitment: "11".repeat(32),
});
// @ts-expect-error Stored host C is mandatory.
buildKaigiUsageProofV1({networkId: options.networkId, callId: options.callId, hostId: options.hostId,
  preRosterRoot: new Uint8Array(32), segmentIndex: 1, durationMs: 1n, billedGas: 0n, blinding: options.blinding});

const {verifyKaigiProofV1, kaigiStaleStateV1} = await import("../../../index.js");
const {blinding: _usageOpening, ...usageStatement} = usageOptions;
const verification: import("../../../index.js").KaigiProofVerificationOptionsV1 = {
  ...usageStatement, action: "usage", usageCommitment: usage.usageCommitment, proof: usage.proof,
  verifyingKeyHash: new Uint8Array(32),
};
const verified: void = verifyKaigiProofV1(verification);
verifyKaigiProofV1({
  networkId: options.networkId, callId: options.callId, hostId: options.hostId, subjectId: options.subjectId,
  participationSequence: 1n, action: "join", commitment: proof.commitment, nullifier: proof.nullifier,
  preRosterRoot: proof.preRosterRoot, proof: proof.proof, verifyingKeyHash: new Uint8Array(32),
});
// @ts-expect-error The pinned key hash is mandatory.
verifyKaigiProofV1({...usageStatement, action: "usage", usageCommitment: usage.usageCommitment, proof: usage.proof});
const stale: "rosterRoot" | "usageContext" | null = kaigiStaleStateV1(new Error("rejected"));
void [_usageOpening, verified, stale];

const kaigi = await import("../../../index.js");
const voucherKey: Uint8Array = kaigi.generateKaigiVoucherKeyV1();
const voucherPublicKey: Uint8Array = kaigi.kaigiVoucherPublicKeyV1(voucherKey);
const tariff = {asset: "definition", pricePerMinute: "0.25", claimWindowMs: kaigi.KAIGI_CLAIM_WINDOW_MIN_MS_V1};
const deposit = {callId: options.callId, instance: new Uint8Array(32), tariff, voucherPublicKey, amount: 12n};
const voucherBody: import("../../../index.js").KaigiUsageVoucherBodyV1 = {
  networkId: options.networkId, instance: new Uint8Array(32), payerId: options.subjectId, serial: 1n, cumulativeMs: 1n,
};
const voucher: Uint8Array = kaigi.signKaigiUsageVoucherV1(voucherBody, voucherKey);
const signature: Uint8Array = kaigi.decodeKaigiUsageVoucherV1(voucher).signature;
kaigi.verifyKaigiUsageVoucherV1(voucher, voucherPublicKey);
const instructions: object[] = [
  kaigi.buildSetKaigiMediaKeyInstruction({callId: options.callId, mediaKeyId: kaigi.kaigiMediaKeyIdV1("ed0120")}),
  kaigi.buildWithdrawKaigiMediaKeyInstruction({callId: options.callId}),
  kaigi.buildSetKaigiTariffInstruction({callId: options.callId, tariff}),
  kaigi.buildFundKaigiUsageInstruction(deposit), kaigi.buildTopUpKaigiUsageInstruction(deposit),
  kaigi.buildClaimKaigiUsageInstruction({
    callId: options.callId, networkId: options.networkId, instance: new Uint8Array(32), voucher, voucherPublicKey,
  }),
  kaigi.buildRefundKaigiUsageInstruction({callId: options.callId, payerId: options.subjectId}),
  kaigi.buildPruneKaigiInstruction({callId: options.callId}),
];
void [signature, instructions, kaigi.kaigiUsageVoucherDigestV1(voucherBody)];
// @ts-expect-error A voucher key never goes on the ledger.
kaigi.buildFundKaigiUsageInstruction({...deposit, voucherKey});
// @ts-expect-error JavaScript numbers do not preserve an exact u64.
kaigi.kaigiUsageVoucherDigestV1({...voucherBody, serial: 1});

import type { KaigiCallParticipation, KaigiCallView, KaigiRelaySummary, ToriiU64 } from "../../../index.js";
declare const standing: KaigiCallParticipation;
declare const summary: KaigiCallView;
declare const relay: KaigiRelaySummary;
const mayAttemptJoin: boolean = standing.admission_granted;
const cutoffs: ToriiU64[] = [standing.expires_at_ms, summary.expires_at_ms, relay.lease_expires_at_ms];
const expired: KaigiCallView["status"] & KaigiCallParticipation["status"] = "expired";
const paid: [Uint8Array, string | undefined, ToriiU64 | undefined] = [
  kaigi.kaigiCallInstanceV1(summary), summary.tariff?.price_per_minute, standing.deposit?.serial,
];
void [paid, kaigi.kaigiCallInstanceV1(standing)];
// @ts-expect-error Admission applies only to the authenticated caller.
void summary.admission_granted;
void [mayAttemptJoin, cutoffs, expired];

import type { KaigiParticipationAccountErrorV1, KaigiProofErrorCodeV1, ToriiClient } from "../../../index.js";
declare const torii: ToriiClient;
declare const foreign: KaigiParticipationAccountErrorV1;
const invalidStatement: KaigiProofErrorCodeV1 = foreign.code;
void [torii.getKaigiCallParticipation("kaigi.universal:room", {originalAccountId: foreign.namedAccountId}), invalidStatement];
// @ts-expect-error The original account is one account ID.
void torii.getKaigiCallParticipation("kaigi.universal:room", {originalAccountId: 1});
