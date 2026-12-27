import {
  buildPacs008Message,
  buildPacs009Message,
  buildSamplePacs008Message,
  buildSamplePacs009Message,
  type BuildPacs008Options,
  type BuildPacs009Options,
  type IsoBridgeStatus,
  type IsoMessageStatusResponse,
  type IsoNativePayment,
  type IsoReportedReturn,
  type IsoNexusSettlement,
  type ToriiClient,
} from "../../../index.js";

// @ts-expect-error Committed describes a pipeline status outside the ISO bridge lifecycle.
const pipelineStatus: IsoBridgeStatus = "Committed";
void pipelineStatus;

// An observation can arrive without a timestamp.
const missingTimestamp: IsoMessageStatusResponse["updated_at_ms"] = null;
void missingTimestamp;

declare const terms: IsoNexusSettlement;
declare const customer: BuildPacs008Options;
declare const bank: BuildPacs009Options;
declare const client: ToriiClient;
declare const observation: IsoMessageStatusResponse;
const payment: IsoNativePayment | null = observation.native_payment;
const height: number | bigint | undefined = payment?.carrier?.height;
const receipt: string | undefined = payment?.business_settlement?.receipt_frame;
const report: IsoReportedReturn | null = observation.reported_return;
if (report) {
  // @ts-expect-error A reported quantity preserves its exact decimal text.
  const rounded: number = report.amount;
  void rounded;
}
void [height, receipt];
const bindings = {
  settlementDate: "2026-02-02",
  debtorAccount: { iban: "GB82WEST12345698765432" },
  creditorAccount: { iban: "GB33BUKB20201555555555" },
};
client.submitIsoMessage({
  ...customer, ...bindings, debtorAgent: { bic: "DEUTDEFF" }, creditorAgent: { bic: "MARKDEFF" },
});
client.submitIsoMessage({ ...bank, ...bindings }, { kind: "pacs.009" });
// @ts-expect-error Torii customer payments require the debtor and creditor agents.
client.submitIsoMessage({ ...customer, ...bindings });
// @ts-expect-error A draft without guaranteed IBANs or settlement date cannot be submitted.
client.submitIsoMessage(bank, { kind: "pacs.009" });
buildPacs008Message(customer);
buildPacs009Message(bank);
buildPacs008Message({ ...customer, fromBic: "DEUTDEFF", toBic: "MARKDEFF", businessMessageId: "msg" });
buildPacs009Message({ ...bank, businessService: "swift.cbprplus.02" });
// @ts-expect-error A payment needs an explicit value.
buildPacs008Message({ ...customer, amount: { currency: "USD" } });
// @ts-expect-error Conflicting amount fields cannot identify one payment.
buildPacs009Message({ ...bank, amount: { currency: "USD", value: "1.50", amount: "100.00" } });
buildSamplePacs008Message({ uetr: customer.uetr, nexusSettlement: terms });
buildSamplePacs009Message({ uetr: bank.uetr, nexusSettlement: terms });
const { uetr: _uetr, ...missingUetr } = customer;
// @ts-expect-error A gateway envelope cannot supply a missing business reference.
buildPacs008Message(missingUetr);
const { nexusSettlement: _terms, ...missingTerms } = bank;
// @ts-expect-error Every native term is mandatory.
buildPacs009Message(missingTerms);
// @ts-expect-error Demo defaults cannot synthesize business authority.
buildSamplePacs008Message();
// @ts-expect-error Demo envelope-only options are incomplete.
buildSamplePacs009Message({ messageSuffix: "envelope" });
// @ts-expect-error NetworkId is an explicit identity, not a string label.
const wrongNetwork: IsoNexusSettlement = { ...terms, networkId: "network" };
// @ts-expect-error A renamed term cannot substitute for exact absolute expiry.
const wrongTerms: IsoNexusSettlement = { ...terms, expiry: "100" };
void wrongNetwork;
void wrongTerms;
