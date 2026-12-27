import { readFileSync } from "node:fs";

export const accountQrVectors = JSON.parse(readFileSync(
  new URL("../../../../fixtures/account/id_commitment_qr_vectors.json", import.meta.url),
  "utf8",
));
const sample = accountQrVectors.svg_sample;
const symbol = accountQrVectors.symbols.find(({ case_id, sentinel }) =>
  case_id === sample.case_id && sentinel === sample.sentinel);

export const accountQrResponse = {
  canonical_id: symbol.literal, literal: symbol.literal, network_prefix: 753,
  error_correction: "M", modules: 192, qr_version: symbol.version, svg: sample.svg,
};
