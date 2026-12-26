import {
  buildCreateCitizenReferendumInstruction,
  buildRegisterCitizenInstruction,
  buildResolveEscrowDisputeInstruction,
} from "../../../index.js";

const created = buildCreateCitizenReferendumInstruction({
  referendumId: "park",
  title: "Park",
  question: "Open it?",
  startHeight: 10,
  endHeight: 20n,
});
const digest: string | null = created.CreateCitizenReferendumV1.details_digest;
const decided = buildResolveEscrowDisputeInstruction({
  escrowId: "hash",
  buyerAmount: "1",
  sellerAmount: 2n,
});
const evidence: string[] = decided.ResolveEscrowDispute.evidence_hashes;
// @ts-expect-error a JavaScript number is not a lossless amount.
buildRegisterCitizenInstruction({ owner: "account", amount: 1 });
void digest;
void evidence;
