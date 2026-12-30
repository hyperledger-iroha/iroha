/** Stock checkpoint and source commitments. Callers supply exact native Norito encodings. */
import { sha3_384 } from "@noble/hashes/sha3.js";

const utf8 = new TextEncoder();
const CHECKPOINT_DOMAIN = utf8.encode("sora-cars/iroha/stock/checkpoint/v1\0");
const SOURCE_DOMAIN = utf8.encode("sora-cars/iroha/stock/source/v1\0");

function encoded(value, name) {
  if (!(value instanceof Uint8Array) || (name !== "replay" && value.length === 0)) {
    throw new TypeError(`${name} requires canonical encoded bytes`);
  }
  return value;
}

/** Length-commit each native field, then sign the unmodified 48-byte SHA3 digest. */
export function stockCheckpointDigestV1({ networkIdBytes, manifestBytes, admissionBytes, checkpointBytes, replay }) {
  const hash = sha3_384.create().update(CHECKPOINT_DOMAIN);
  const length = new Uint8Array(8);
  const view = new DataView(length.buffer);
  for (const [name, part] of Object.entries({ networkIdBytes, manifestBytes, admissionBytes, checkpointBytes, replay })) {
    const bytes = encoded(part, name);
    view.setBigUint64(0, BigInt(bytes.length), true);
    hash.update(length).update(bytes);
  }
  return hash.digest();
}

/** Bind the proof to the entire pre-settlement session archive, including its current revision. */
export function stockReplayProofBytesV1(sessionRecordBytes) {
  const digest = sha3_384.create().update(SOURCE_DOMAIN).update(encoded(sessionRecordBytes, "sessionRecordBytes")).digest();
  const result = new Uint8Array(4 + digest.length);
  result.set(utf8.encode("SCP1"));
  result.set(digest, 4);
  return result;
}
