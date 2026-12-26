/** Canonical compact CNTR metadata codecs shared with manifest serialization. */
import { contractMetadataCodecsV1 } from "./noritoContractCodecs.js";
import { toBuffer, withNoritoCompactLengths } from "./noritoValueCodecs.js";

function metadataCodec(kind) {
  if (!Object.hasOwn(contractMetadataCodecsV1, kind)) throw new TypeError("unknown contract metadata value");
  return contractMetadataCodecsV1[kind];
}

/** Decode one authenticated CNTR value and reject noncanonical or trailing bytes. */
export function decodeContractMetadataValueV1(kind, input) {
  const [encode, decode] = metadataCodec(kind);
  const bytes = toBuffer(input);
  return withNoritoCompactLengths(() => {
    const value = decode(bytes, `CNTR.${kind}`);
    if (!encode(value, `CNTR.${kind}`).equals(bytes)) throw new TypeError(`CNTR.${kind} has noncanonical bytes`);
    return value;
  });
}

/** Encode one metadata value with the canonical compact Norito layout. */
export function encodeContractMetadataValueV1(kind, value) {
  const [encode] = metadataCodec(kind);
  return withNoritoCompactLengths(() => encode(value, `CNTR.${kind}`));
}
