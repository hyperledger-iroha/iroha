import { ml_kem768 } from "@noble/post-quantum/ml-kem.js";
import { sha3_256 } from "@noble/hashes/sha3.js";
import { equalBytes } from "@noble/curves/utils.js";

export const APP_KEY_BYTES = 1184;
export const PRIVATE_KEY_BYTES = 2400;
export const WALLET_CIPHERTEXT_BYTES = 1088;

export function validateAppPublicKey(publicKey) {
  if (publicKey.length !== APP_KEY_BYTES || !publicKey.some(Boolean)) {
    throw new RangeError("invalid ML-KEM-768 app public key");
  }
  ml_kem768.prepare(publicKey).clean();
}

export function connectKeyPair(input) {
  if (!input) {
    const { publicKey, secretKey } = ml_kem768.keygen();
    return { publicKey, privateKey: secretKey };
  }
  const { publicKey, privateKey } = input;
  validateAppPublicKey(publicKey);
  if (privateKey.length !== PRIVATE_KEY_BYTES ||
      !equalBytes(ml_kem768.getPublicKey(privateKey), publicKey) ||
      !equalBytes(privateKey.subarray(-64, -32), sha3_256(publicKey)) ||
      !privateKey.subarray(-32).some(Boolean)) {
    throw new TypeError("invalid ML-KEM-768 app key pair");
  }
  // dkPKE is three polynomials with two 12-bit coefficients in each three octets.
  const polynomial = privateKey.subarray(0, 1152);
  for (let i = 0; i < polynomial.length; i += 3) {
    if ((polynomial[i] | ((polynomial[i + 1] & 15) << 8)) >= 3329 ||
        ((polynomial[i + 1] >>> 4) | (polynomial[i + 2] << 4)) >= 3329) {
      throw new TypeError("noncanonical ML-KEM-768 private key");
    }
  }
  return { publicKey, privateKey };
}

export function decapsulateConnectSecret(privateKey, walletCiphertext) {
  return ml_kem768.decapsulate(walletCiphertext, privateKey);
}
