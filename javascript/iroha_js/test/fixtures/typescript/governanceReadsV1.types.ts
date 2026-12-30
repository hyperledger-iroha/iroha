import { ToriiClient } from "../../../index.js";

declare const client: ToriiClient;
declare const canonicalAuth: Parameters<ToriiClient["getCitizenshipReleaseV1"]>[0]["canonicalAuth"];

async function reads(): Promise<void> {
  const page = await client.listGovernanceReferendaV1({ canonicalAuth, limit: 10 });
  const height: string = page.clock.current_height;
  const own: "AYE" | "NAY" | "ABSTAIN" | undefined = page.referenda[0]?.own_ballot?.direction;
  // @ts-expect-error rows are read-only.
  page.referenda = [];
  const escrow = await client.getAssetEscrowV1("hash:00", { canonicalAuth });
  // @ts-expect-error an unknown escrow is null.
  void escrow.escrow;
  const release = await client.getCitizenshipReleaseV1({ canonicalAuth });
  for (const blocker of release.blockers) {
    if (blocker.code === "OPEN_REFERENDUM_PROPOSAL" || blocker.code === "OPEN_REFERENDUM_BALLOT") {
      const id: string = blocker.referendum_id;
      void id;
    } else {
      const id: string = blocker.governance_attempt_id;
      const slots: ReadonlyArray<string> = blocker.pending_pulse_slots;
      const remedy: "WAIT_FOR_EXACT_PULSE" | null = blocker.pulse_remedy;
      void [slots, remedy];
      void id;
    }
  }
  await client.listCourtDisputesV1({ canonicalAuth, status: "RESOLVED" });
  // @ts-expect-error only the docket has a status.
  await client.listAssetEscrowsV1({ canonicalAuth, status: "RESOLVED" });
  // @ts-expect-error every read is signed.
  await client.listParliamentAttemptsV1({});
  void [height, own];
}
void reads;
