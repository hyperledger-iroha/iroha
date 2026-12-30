// SPDX-License-Identifier: Apache-2.0

import { ToriiClient, type RequiredCanonicalRequestOptions } from "../../../index.js";

declare const client: ToriiClient;
declare const options: RequiredCanonicalRequestOptions;
declare const id: string;

const reads: Promise<Buffer>[] = [
  client.getEconomicFacilityWireV1(id, options),
  client.getEconomicMandateWireV1(id, options),
  client.getEconomicOrderWireV1(id, options),
  client.getEconomicReceiptWireV1(id, options),
  client.getEconomicPetitionWireV1(id, id, options),
  client.getEconomicParticipationWireV1(id, options),
  client.getOwnEconomicParticipationWireV1(id, options),
];
void reads;
// @ts-expect-error Every GET requires explicit signing credentials.
client.getEconomicReceiptWireV1(id, {});
// @ts-expect-error Petitions require both the facility and case identifier.
client.getEconomicPetitionWireV1(id, options);
// @ts-expect-error There is no other-account selector.
client.getOwnEconomicParticipationWireV1(id, { ...options, accountId: "someone@sora" });
// @ts-expect-error A decoded application status is unavailable in an opaque Buffer.
void client.getEconomicOrderWireV1(id, options).then((bytes) => bytes.status);
