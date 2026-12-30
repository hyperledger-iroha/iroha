import {
  AnonymousBallotWalletV1,
  type AnonymousBallotRecordsV1,
  type AnonymousBallotClientV1,
  type NetworkId,
  type RequiredCanonicalRequestOptions,
  type ToriiClient,
} from "../../index.js";

declare const pin: NetworkId;
declare const records: AnonymousBallotRecordsV1;
declare const signal: AbortSignal;
declare const auth: RequiredCanonicalRequestOptions;
declare const torii: ToriiClient;
declare const ballots: AnonymousBallotClientV1;
declare const enrollment: { accountId: string; bodyContext: Uint8Array; assignmentId: string };
const wallet = new AnonymousBallotWalletV1("/owner/seat", pin);
const draft = await wallet.prepareRegistration(enrollment, signal);
await torii.draftAnonymousParliamentInstructionV1("credentials", draft.instruction, draft.expectedFrame, auth);
const acknowledgement: string = await wallet.disclosure(records);
const envelope = await wallet.prepareBallot({ ...records, choice: "abstain", acknowledgement }, signal);
await ballots.submitAnonymousBallot(envelope, signal);
// @ts-expect-error A pin is an authenticated NetworkId object.
new AnonymousBallotWalletV1("/owner/seat", "chain");
// @ts-expect-error A choice requires the full acknowledgement.
wallet.prepareBallot({ ...records, choice: "nay" });
// @ts-expect-error Only explicit canonical choices can be locked.
wallet.prepareBallot({ ...records, choice: "yes", acknowledgement });
// @ts-expect-error Credentials are generated and retained by the native wallet.
wallet.prepareRegistration({ ...enrollment, credential: new Uint8Array(48) });
