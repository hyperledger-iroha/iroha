import type {ToriiBrowserClient, InstitutionalPipelineSubmissionV1, InstitutionalPipelineAcknowledgementV1} from "../../../browser.js";
import type {InstitutionalCancellationReadConstraintsV1} from "../../../transaction-codec.js";

declare const client: ToriiBrowserClient;
declare const req: InstitutionalPipelineSubmissionV1;
const result: Promise<InstitutionalPipelineAcknowledgementV1> = client.submitVerifiedInstitutionalTransactionV1(req);
void result;
declare const approved: Extract<InstitutionalCancellationReadConstraintsV1, {operation: "cancel_approve"}>;
// @ts-expect-error An original cancellation approval cannot become a proposal.
client.submitVerifiedInstitutionalTransactionV1({...req, operation:"cancel_propose", constraints:approved});
// @ts-expect-error The transport route has a single literal spelling.
client.submitVerifiedInstitutionalTransactionV1({...req, path:"/v1/pipeline/transactions/"});
