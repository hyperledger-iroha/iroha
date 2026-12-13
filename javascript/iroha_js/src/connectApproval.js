import { verifyAigisSignature } from "./aigisVerify.js";
import { bls12_381 } from "@noble/curves/bls12-381.js";
import { secp256k1 } from "@noble/curves/secp256k1.js";
import { ml_dsa65, ml_dsa87 } from "@noble/post-quantum/ml-dsa.js";
import { bytesToHex, concatBytes } from "@noble/hashes/utils.js";
import { gost256B, gost256C, gost256D, gost512A, gost512B } from "@li0ard/gost/gost3410.js";
import { streebog256, streebog512 } from "@li0ard/gost/streebog.js";
import { sm2 } from "sm-crypto-v2";
import { verifyEd25519Strict } from "./ed25519Strict.js";

// These are iroha_crypto::Algorithm wire tags. I105 curve IDs have their own registry.
const suites = [
  ["ed25519", 64], ["secp256k1", 64], ["bls_normal", 96], ["bls_small", 48],
  ["ml-dsa", 3309], ["gost3410-2012-256-paramset-a", 64],
  ["gost3410-2012-256-paramset-b", 64], ["gost3410-2012-256-paramset-c", 64],
  ["gost3410-2012-512-paramset-a", 128], ["gost3410-2012-512-paramset-b", 128],
  ["sm2", 64], ["ml-dsa-87", 4627], ["aigis-sig2-sm3", 2445],
];

export function connectSignatureSuite(tag) {
  if (!Number.isInteger(tag) || tag < 0 || tag >= suites.length) throw new RangeError("unknown Connect signature algorithm");
  const suite = suites[tag];
  return { algorithm: suite[0], signatureLength: suite[1] };
}

export function connectSignatureTag(algorithm) {
  const tag = suites.findIndex(([name]) => name === algorithm);
  if (tag === -1) throw new RangeError("unknown account signature algorithm");
  return tag;
}

// SM2 public keys include a two-byte length, a distinguished ID and a SEC1 point.
export const MAX_ACCOUNT_PUBLIC_KEY_BYTES = 2 + 8191 + 65;
export const MAX_ACCOUNT_SIGNATURE_BYTES = Math.max(...suites.map(([, length]) => length));
// The largest single-key authority witness, the envelope's fourth field
// (specs/account_id_commitment.md section 5.2), with its field prefix: prefix 3,
// variant tag 4, framed algorithm 5, key field prefix 3, key count 8, then the key.
export const MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES = 3 + 4 + 5 + 3 + 8 + MAX_ACCOUNT_PUBLIC_KEY_BYTES;
// The unpacked Norito vector has an eight-byte field length for each signature byte.
export const MAX_SIGNED_ENVELOPE_OVERHEAD =
  MAX_ACCOUNT_SIGNATURE_BYTES * 9 + 128 + MAX_SINGLE_AUTHORITY_WITNESS_FIELD_BYTES;

export function connectSignatureLength(algorithm) {
  return suites.find(suite => suite[0] === algorithm)?.[1];
}

function reverseComponents(bytes) {
  const half = bytes.length / 2;
  return concatBytes(Uint8Array.from(bytes.subarray(0, half)).reverse(),
                     Uint8Array.from(bytes.subarray(half)).reverse());
}

export function verifyConnectSignature(tag, signature, message, publicKey) {
  if (signature.length !== connectSignatureSuite(tag).signatureLength) return false;
  try {
    switch (tag) {
      case 0: return verifyEd25519Strict(message, signature, publicKey);
      case 1: return secp256k1.verify(signature, message, publicKey, { prehash: true, lowS: true });
      case 2:
      case 3: {
        const group = tag === 2 ? bls12_381.longSignatures : bls12_381.shortSignatures;
        const prefix = new TextEncoder().encode(
          `BLS_SIG_BLS12381G${tag === 2 ? 2 : 1}_XMD:SHA-256_SSWU_RO_NUL_for signing messages`,
        );
        return group.verify(signature, group.hash(concatBytes(prefix, message), Uint8Array.of(1)), publicKey);
      }
      case 4: return ml_dsa65.verify(signature, message, publicKey);
      case 12: return verifyAigisSignature(signature, message, publicKey);
      case 11: return ml_dsa87.verify(signature, message, publicKey);
      case 10: {
        const idLength = (publicKey[0] << 8) | publicKey[1];
        if (idLength > 8191 || publicKey.length !== 2 + idLength + 65 || publicKey[2 + idLength] !== 4) return false;
        const userId = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(publicKey.subarray(2, 2 + idLength));
        return sm2.doVerifySignature(message, bytesToHex(signature), bytesToHex(publicKey.subarray(2 + idLength)), { hash: true, userId });
      }
      default: {
        // Iroha encodes GOST coordinates and signature scalars in little endian.
        const curve = [gost256B, gost256C, gost256D, gost512A, gost512B][tag - 5];
        const digest = tag < 8 ? streebog256(message) : streebog512(message);
        return curve.verify(reverseComponents(publicKey), digest, reverseComponents(signature));
      }
    }
  } catch {
    return false;
  }
}
