import {
  inspectInstitutionalCancellationWrapperV1,
  inspectInstitutionalCancellationTransactionOriginalV1,
  inspectInstitutionalCancellationSignedOriginalV1,
  type InstitutionalCancellationWrapperConstraintsV1,
  type InstitutionalCancellationReadConstraintsV1,
} from '../../../transaction-codec.js';
declare const target: InstitutionalCancellationWrapperConstraintsV1;
declare const selected: InstitutionalCancellationReadConstraintsV1;
const bytes = new Uint8Array();
const wrapper = inspectInstitutionalCancellationWrapperV1(bytes, target);
const status: 'structural-only' = wrapper.status;
const original = inspectInstitutionalCancellationTransactionOriginalV1(bytes, selected);
if (original.operation.kind === 'cancel_propose') {
  const expectation: string = original.operation.expectedCancellationProposalIdHex;
  const nonce: string = original.operation.proposalNonceHex;
  void [expectation, nonce];
} else {
  const observed: string = original.operation.wrapper.proposalIdHex;
  void observed;
}
const recovery = inspectInstitutionalCancellationSignedOriginalV1(bytes, bytes, selected);
const verified: true = recovery.signatureValid;
const gaps: readonly string[] = recovery.unresolvedNativeJoins;
const fee: string | null = recovery.executionFee.gasLimit;
// @ts-expect-error cancel_approve requires retained exact wrapper bytes.
const missingWrapper: InstitutionalCancellationReadConstraintsV1 = { ...target, networkPrefix: 369, signingPublicKey: bytes, payerAccountId: 'reviewed', instructionsHashHex: 'selected', operation: 'cancel_approve' };
// @ts-expect-error cancel_propose cannot substitute a retained wrapper.
const substitutedWrapper: InstitutionalCancellationReadConstraintsV1 = { ...target, networkPrefix: 369, signingPublicKey: bytes, payerAccountId: 'reviewed', instructionsHashHex: 'selected', operation: 'cancel_propose', wrapperNonceHex: 'selected', cancellationNativeBytes: bytes };
void [status, verified, gaps, fee, missingWrapper, substitutedWrapper];
