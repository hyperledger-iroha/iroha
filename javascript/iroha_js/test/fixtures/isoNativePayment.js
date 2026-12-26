/** Exact payer-selected ISO payment terms shared by builder and transport tests. */
import { NetworkId } from "../../src/networkId.js";

export const ISO_PAYMENT_INTENT = Object.freeze({
  uetr: "123e4567-e89b-42d3-a456-426614174000",
  nexusSettlement: Object.freeze({
    networkId: NetworkId.parse("hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"),
    expiresAtHeight: 100n,
    sourceAccountId: "soraQｹnﾒﾏﾏﾉDm5ﾇ5ﾎｱ8E2vﾄkﾜ7LﾅｻpXﾎBﾄｲt8ヰ2s3LfcｺﾘmtKz9ﾏｴoFﾀｻﾉﾅRK7ﾍPS9FST",
    targetAccountId: "soraQﾏｽkVmvTHﾂﾇwｱ4ヱﾌﾌFFﾒHkﾂnﾏWﾆﾍsG9fiﾑﾒmﾑuﾇ82ｴSetxhﾜjﾑeXｵcSjﾁLU8K1YRT",
    assetDefinitionId: "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
  }),
});

/** One directly routed payment with the IBAN and agent fields Torii requires. */
export const ISO_SUBMISSION_FIELDS = Object.freeze({
  ...ISO_PAYMENT_INTENT,
  settlementDate: "2026-02-02",
  debtorAccount: { iban: "GB82WEST12345698765432" },
  creditorAccount: { iban: "GB33BUKB20201555555555" },
  debtorAgent: { bic: "DEUTDEFF" },
  creditorAgent: { bic: "MARKDEFF" },
});
