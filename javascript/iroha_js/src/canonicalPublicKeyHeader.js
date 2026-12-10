import { Buffer } from "buffer";

/**
 * Header naming the single-key signer of a canonical V1 request
 * (`specs/account_id_commitment.md` section 6.3). It never enters the signed
 * canonical message.
 */
export const CANONICAL_REQUEST_PUBLIC_KEY_HEADER = "X-Iroha-Public-Key";

/**
 * Longest canonical public-key payload, an SM2 key with the longest
 * distinguishing identifier (`iroha_crypto::MAX_PUBLIC_KEY_PAYLOAD_BYTES`).
 */
export const CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1 = 2 + Math.floor(0xffff / 8) + 65;

/** Base64 length of {@link CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1}: 11,012 characters. */
export const CANONICAL_REQUEST_MAX_PUBLIC_KEY_HEADER_CHARS_V1 =
  4 * Math.ceil(CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1 / 3);

/**
 * Encode a single-key signer for the canonical V1 `X-Iroha-Public-Key` header:
 * strict padded base64 (RFC 4648 section 4, no line breaks) of the algorithm's
 * canonical public-key bytes without an algorithm tag, as Rust's
 * `canonical_request_public_key_header_value` does.
 *
 * @param {Buffer | ArrayBuffer | ArrayBufferView} publicKey 1 to 8,258 key bytes
 * @returns {string} at most 11,012 characters
 */
export function canonicalRequestPublicKeyHeaderValue(publicKey) {
  let bytes;
  if (ArrayBuffer.isView(publicKey)) {
    bytes = Buffer.from(publicKey.buffer, publicKey.byteOffset, publicKey.byteLength);
  } else if (publicKey instanceof ArrayBuffer) {
    bytes = Buffer.from(publicKey);
  } else {
    throw new TypeError("canonical request public key must be bytes");
  }
  if (bytes.length === 0 || bytes.length > CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1) {
    throw new RangeError(
      `canonical request public key must have 1...${CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1} bytes`,
    );
  }
  return bytes.toString("base64");
}
