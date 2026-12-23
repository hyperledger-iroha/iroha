import { Buffer } from "buffer";
import { ed25519 } from "@noble/curves/ed25519.js";
import { hkdf } from "@noble/hashes/hkdf.js";
import { sha256, sha512 } from "@noble/hashes/sha2.js";
import { shake256 } from "@noble/hashes/sha3.js";
import { equalBytes, randomBytes } from "@noble/post-quantum/utils.js";
import { genCrystals, XOF128 } from "@noble/post-quantum/_crystals.js";
import { ml_dsa65, ml_dsa87, PARAMS } from "@noble/post-quantum/ml-dsa.js";
import { verifyEd25519Strict } from "./ed25519Strict.js";
import {
  entropyToMnemonic,
  generateMnemonic,
  mnemonicToEntropy,
  validateMnemonic,
} from "@scure/bip39";
import { wordlist as englishWordlist } from "@scure/bip39/wordlists/english.js";
import {
  CRYPTO_ALGORITHMS,
  normalizeCryptoAlgorithm,
} from "./cryptoAlgorithms.js";
import {
  KAIGI_EMPTY_ROSTER_ROOT_HEX_V1,
  sampleKaigiBlindingV1,
} from "./kaigiScalarV1.js";
import { kaigiStaleStateV1 } from "./kaigiStaleStateV1.js";

export {
  CRYPTO_ALGORITHMS,
  KAIGI_EMPTY_ROSTER_ROOT_HEX_V1,
  kaigiStaleStateV1,
  normalizeCryptoAlgorithm,
};

const ED25519_SEED_LENGTH = 32;
const ED25519_PUBLIC_KEY_LENGTH = 32;
const ED25519_PRIVATE_KEY_LENGTH = 64;
const RECOVERY_PHRASE_WORD_COUNTS = new Set([12, 24]);
const RECOVERY_PHRASE_STRENGTH_BITS = new Map([
  [12, 128],
  [24, 256],
]);
const RECOVERY_ENTROPY_LENGTH_TO_WORD_COUNT = new Map([
  [16, 12],
  [32, 24],
]);

export const SM2_PRIVATE_KEY_LENGTH = 32;
export const SM2_PUBLIC_KEY_LENGTH = 65;
export const SM2_SIGNATURE_LENGTH = 64;
export const SM2_DEFAULT_DISTINGUISHED_ID = "1234567812345678";
export const PRIVACY_FFI_VERSION_V1 = 1;
export const PRIVACY_REQUIRED_BRIDGE_ABI_VERSION = 34;
export const PRIVACY_COMPILED_PROFILE_CATALOG_ARCHIVE_MAX_BYTES = 256 * 1024;
export const PRIVACY_COMPILED_PROFILE_CATALOG_VALIDATION_STATUS_V1 = Object.freeze({
  VALID: 0,
  NULL_POINTER: 1,
  EMPTY: 2,
  ARCHIVE_TOO_LARGE: 3,
  DECODE_RESOURCE_LIMIT: 4,
  SCHEMA_MISMATCH: 5,
  NON_CANONICAL: 6,
  MALFORMED_ARCHIVE: 7,
  INVALID_CATALOG: 8,
});
export const PRIVACY_FFI_STATUS_ERROR = 1;
export const PRIVACY_FFI_ERROR_NULL_POINTER = 1;
export const PRIVACY_FFI_ERROR_MALFORMED_NORITO = 2;
export const PRIVACY_FFI_ERROR_UNSUPPORTED_ALGORITHM = 3;
export const PRIVACY_FFI_ERROR_PRODUCTION_DISABLED = 4;
export const PRIVACY_FFI_ERROR_INVALID_REQUEST = 5;
function normalizeSeed(seed) {
  const buffer = toBuffer(seed, "seed");
  if (buffer.length !== ED25519_SEED_LENGTH) {
    throw new Error("key-generation seed must be exactly 32 bytes");
  }
  return Buffer.from(buffer);
}

function normalizePublicKey(publicKey) {
  const buffer = toBuffer(publicKey, "publicKey");
  if (buffer.length !== ED25519_PUBLIC_KEY_LENGTH) {
    throw new Error("ed25519 public key must be 32 bytes");
  }
  return Buffer.from(buffer);
}

function extractSeed(privateKey) {
  const buffer = toBuffer(privateKey, "privateKey");
  if (buffer.length === ED25519_SEED_LENGTH) {
    return Buffer.from(buffer);
  }
  if (buffer.length === ED25519_PRIVATE_KEY_LENGTH) {
    const seed = Buffer.from(buffer.subarray(0, ED25519_SEED_LENGTH));
    const publicKey = Buffer.from(buffer.subarray(ED25519_SEED_LENGTH));
    const derivedPublic = Buffer.from(ed25519.getPublicKey(seed));
    if (!derivedPublic.equals(publicKey)) {
      throw new Error("ed25519 private key payload has mismatched public key");
    }
    return seed;
  }
  throw new Error("ed25519 private key must be 32-byte seed or 64-byte seed+public");
}

function toBuffer(value, name) {
  if (Buffer.isBuffer(value)) {
    return value;
  }
  if (typeof value === "string") {
    return Buffer.from(value, "utf8");
  }
  if (ArrayBuffer.isView(value)) {
    return Buffer.from(value.buffer, value.byteOffset, value.byteLength);
  }
  if (value instanceof ArrayBuffer) {
    return Buffer.from(value);
  }
  throw new TypeError(`${name} must be a Buffer, string, or ArrayBuffer view`);
}

function unsupported(operation) {
  throw new Error(`${operation} is unavailable in browser-only crypto builds.`);
}

const ML_DSA_SUITES = new Map([
  [CRYPTO_ALGORITHMS.ML_DSA, { signer: ml_dsa65, params: PARAMS[3] }],
  [CRYPTO_ALGORITHMS.ML_DSA_87, { signer: ml_dsa87, params: PARAMS[5] }],
]);
const ML_DSA_SEED_SALT = Buffer.from("iroha:ml-dsa:keygen:v1");
const ML_DSA_Q = 8380417;
const mlDsaRing = genCrystals({
  N: 256, Q: ML_DSA_Q, F: 8347681, ROOT_OF_UNITY: 1753,
  brvBits: 8, isKyber: false, newPoly: (n) => new Int32Array(n),
});

function generateMlDsaKeyPair(algorithm, signer, seed) {
  const input = seed === undefined ? randomBytes(32) : normalizeSeed(seed);
  let fipsSeed = input;
  try {
    if (!input.some((byte) => byte !== 0)) throw new Error("ML-DSA seed must not be all zero");
    if (seed !== undefined) {
      fipsSeed = hkdf(sha512, input, ML_DSA_SEED_SALT, Buffer.from(`iroha:${algorithm}:fips204:keypair`), 32);
    }
    const { publicKey, secretKey } = signer.keygen(fipsSeed);
    return {
      algorithm,
      publicKey: Buffer.from(publicKey),
      privateKey: Buffer.from(secretKey.buffer, secretKey.byteOffset, secretKey.byteLength),
      distid: null,
    };
  } finally {
    if (fipsSeed !== input) fipsSeed.fill(0);
    input.fill(0);
  }
}

// Accumulate one entry of ExpandA(ρ) times a secret polynomial in the NTT domain
// (FIPS 204 RejNTTPoly). Each product fits exactly in a JavaScript number.
function addMlDsaMatrixProduct(sum, readBlock, polynomial) {
  let index = 0;
  while (index < sum.length) {
    const bytes = readBlock();
    for (let i = 0; i < bytes.length && index < sum.length; i += 3) {
      const coefficient = bytes[i] | (bytes[i + 1] << 8) | ((bytes[i + 2] & 0x7f) << 16);
      if (coefficient < ML_DSA_Q) {
        sum[index] = mlDsaRing.mod(sum[index] + coefficient * polynomial[index]);
        index++;
      }
    }
  }
}

// An expanded signing key commits to both t0 and H(pk). Deriving only t1
// with getPublicKey would accept a damaged t0 or tr before wallet signing.
function mlDsaPublicKeyFromPrivate({ signer, params: { K, L, ETA } }, secret) {
  if (secret.length !== signer.lengths.secretKey) throw new Error("invalid ML-DSA private key length");
  const etaCoder = mlDsaRing.bitsCoder(ETA === 4 ? 4 : 3, {
    decode(value) {
      if (value > 2 * ETA) throw new Error("invalid ML-DSA secret coefficient");
      return ETA - value;
    },
  });
  const rawCoder = (bits) => mlDsaRing.bitsCoder(bits, { decode: (x) => x, encode: (x) => x });
  const lowCoder = rawCoder(13);
  const highCoder = rawCoder(10);
  const rho = secret.subarray(0, 32);
  const expand = XOF128(rho);
  const publicKey = Buffer.alloc(signer.lengths.publicKey);
  publicKey.set(rho);
  const secretVectors = [];
  const sum = new Int32Array(256);
  const view = (offset, coder) => secret.subarray(offset, offset + coder.bytesLen);
  let mismatch = 0;
  try {
    let offset = 128; // rho[32], K[32], tr[64], then s1[L], s2[K], t0[K]
    for (let i = 0; i < L + K; i++, offset += etaCoder.bytesLen) {
      const poly = etaCoder.decode(view(offset, etaCoder));
      secretVectors.push(i < L ? mlDsaRing.NTT.encode(poly) : poly);
    }
    for (let row = 0; row < K; row++, offset += lowCoder.bytesLen) {
      sum.fill(0);
      for (let col = 0; col < L; col++) {
        addMlDsaMatrixProduct(sum, expand.get(col, row), secretVectors[col]);
      }
      mlDsaRing.NTT.decode(sum);
      const encodedLow = lowCoder.decode(view(offset, lowCoder));
      for (let i = 0; i < sum.length; i++) {
        const t = mlDsaRing.mod(sum[i] + secretVectors[L + row][i]);
        const high = (t + 4095) >>> 13;
        const low = t - (high << 13);
        mismatch |= encodedLow[i] ^ (4096 - low);
        sum[i] = high;
      }
      encodedLow.fill(0);
      publicKey.set(highCoder.encode(sum), 32 + row * highCoder.bytesLen);
    }
    if (mismatch !== 0 || !publicKey.some((byte) => byte !== 0) ||
        !equalBytes(shake256(publicKey, { dkLen: 64 }), secret.subarray(64, 128))) {
      throw new Error("inconsistent ML-DSA private key");
    }
    return publicKey;
  } finally {
    expand.clean();
    sum.fill(0);
    for (const poly of secretVectors) poly.fill(0);
  }
}

export function supportedCryptoAlgorithms() {
  return [CRYPTO_ALGORITHMS.ED25519, ...ML_DSA_SUITES.keys()];
}

/** Generate a signing key pair, optionally from a 32-byte secret seed. */
export function generateKeyPair(options = {}) {
  const algorithm = normalizeCryptoAlgorithm(options.algorithm);
  const suite = ML_DSA_SUITES.get(algorithm);
  if (suite) return generateMlDsaKeyPair(algorithm, suite.signer, options.seed);
  if (algorithm !== CRYPTO_ALGORITHMS.ED25519) return unsupported(`generateKeyPair(${algorithm})`);
  const seed = options.seed === undefined ? Buffer.from(ed25519.utils.randomSecretKey()) : normalizeSeed(options.seed);
  return { algorithm, publicKey: Buffer.from(ed25519.getPublicKey(seed)), privateKey: seed };
}

/** Derive the public key committed by an algorithm-specific private key. */
export function publicKeyFromPrivate(privateKey, options = {}) {
  const algorithm = normalizeCryptoAlgorithm(options.algorithm);
  const suite = ML_DSA_SUITES.get(algorithm);
  if (suite) {
    const secret = Buffer.from(toBuffer(privateKey, "privateKey"));
    try {
      return mlDsaPublicKeyFromPrivate(suite, secret);
    } finally {
      secret.fill(0);
    }
  }
  if (algorithm !== CRYPTO_ALGORITHMS.ED25519) return unsupported(`publicKeyFromPrivate(${algorithm})`);
  return Buffer.from(ed25519.getPublicKey(extractSeed(privateKey)));
}

export function loadKeyPair(privateKey, options = {}) {
  const algorithm = normalizeCryptoAlgorithm(options.algorithm);
  if (!ML_DSA_SUITES.has(algorithm) && algorithm !== CRYPTO_ALGORITHMS.ED25519) {
    return unsupported(`loadKeyPair(${algorithm})`);
  }
  if (algorithm === CRYPTO_ALGORITHMS.ED25519) {
    const seed = extractSeed(privateKey);
    return { algorithm, publicKey: Buffer.from(ed25519.getPublicKey(seed)), privateKey: seed, distid: null };
  }
  const secret = Buffer.from(toBuffer(privateKey, "privateKey"));
  try {
    const publicKey = mlDsaPublicKeyFromPrivate(ML_DSA_SUITES.get(algorithm), secret);
    return { algorithm, publicKey, privateKey: secret, distid: null };
  } catch (error) {
    secret.fill(0);
    throw error;
  }
}

/**
 * Sign a message using an Ed25519 private key.
 * @param {ArrayBufferView | ArrayBuffer | Buffer | string} message
 * @param {ArrayBufferView | ArrayBuffer | Buffer} privateKey
 * @returns {Buffer}
 */
export function signEd25519(message, privateKey) {
  const messageBuffer = toBuffer(message, "message");
  const seed = extractSeed(privateKey);
  return Buffer.from(ed25519.sign(messageBuffer, seed));
}

/**
 * Verify an Ed25519 signature.
 * @param {ArrayBufferView | ArrayBuffer | Buffer | string} message
 * @param {ArrayBufferView | ArrayBuffer | Buffer} signature
 * @param {ArrayBufferView | ArrayBuffer | Buffer} publicKey
 * @returns {boolean}
 */
export function verifyEd25519(message, signature, publicKey) {
  const messageBuffer = toBuffer(message, "message");
  const signatureBuffer = toBuffer(signature, "signature");
  const publicKeyBuffer = normalizePublicKey(publicKey);
  return verifyEd25519Strict(messageBuffer, signatureBuffer, publicKeyBuffer);
}

function recoveryPhraseWords(phrase) {
  if (typeof phrase !== "string") {
    throw new TypeError("recovery phrase must be a string");
  }
  return phrase.normalize("NFKD").trim().toLowerCase().split(/\s+/).filter(Boolean);
}

export function normalizeRecoveryPhrase(phrase) {
  const words = recoveryPhraseWords(phrase);
  const wordCount = words.length;
  if (!RECOVERY_PHRASE_WORD_COUNTS.has(wordCount)) {
    throw new Error("recovery phrase must contain 12 or 24 words");
  }
  const normalizedPhrase = words.join(" ");
  if (!validateMnemonic(normalizedPhrase, englishWordlist)) {
    throw new Error("recovery phrase checksum or word list is invalid");
  }
  return { phrase: normalizedPhrase, words, wordCount };
}

export function validateRecoveryPhrase(phrase) {
  try {
    normalizeRecoveryPhrase(phrase);
    return true;
  } catch {
    return false;
  }
}

export function generateRecoveryPhrase(wordCount = 24) {
  const strength = RECOVERY_PHRASE_STRENGTH_BITS.get(wordCount);
  if (!strength) {
    throw new Error("recovery phrase word count must be 12 or 24");
  }
  return normalizeRecoveryPhrase(generateMnemonic(englishWordlist, strength));
}

export function entropyToRecoveryPhrase(entropy) {
  const buffer = toBuffer(entropy, "entropy");
  if (!RECOVERY_ENTROPY_LENGTH_TO_WORD_COUNT.has(buffer.length)) {
    throw new Error("recovery phrase entropy must be 16 or 32 bytes");
  }
  return normalizeRecoveryPhrase(entropyToMnemonic(buffer, englishWordlist));
}

export function recoveryPhraseToEntropy(phrase) {
  const recovery = normalizeRecoveryPhrase(phrase);
  return Buffer.from(mnemonicToEntropy(recovery.phrase, englishWordlist));
}

export function deriveEd25519SeedFromRecoveryPhrase(phrase) {
  const entropy = recoveryPhraseToEntropy(phrase);
  return entropy.length === ED25519_SEED_LENGTH
    ? entropy
    : Buffer.from(sha256(entropy));
}

export function ed25519SeedToRecoveryPhrase(privateKey) {
  return entropyToRecoveryPhrase(extractSeed(privateKey));
}

export function sign(message, privateKey, options = {}) {
  const algorithm = normalizeCryptoAlgorithm(options.algorithm);
  const suite = ML_DSA_SUITES.get(algorithm);
  if (suite) {
    const secret = Buffer.from(toBuffer(privateKey, "privateKey"));
    try {
      mlDsaPublicKeyFromPrivate(suite, secret);
      return Buffer.from(suite.signer.sign(toBuffer(message, "message"), secret));
    } finally {
      secret.fill(0);
    }
  }
  if (algorithm !== CRYPTO_ALGORITHMS.ED25519) return unsupported(`sign(${algorithm})`);
  return signEd25519(message, privateKey);
}

export function verify(message, signature, publicKey, options = {}) {
  const algorithm = normalizeCryptoAlgorithm(options.algorithm);
  const suite = ML_DSA_SUITES.get(algorithm);
  if (suite) {
    const key = toBuffer(publicKey, "publicKey");
    const sig = toBuffer(signature, "signature");
    const bytes = toBuffer(message, "message");
    if (key.length !== suite.signer.lengths.publicKey || !key.some((byte) => byte !== 0) ||
        sig.length !== suite.signer.lengths.signature) return false;
    return suite.signer.verify(sig, bytes, key);
  }
  if (algorithm !== CRYPTO_ALGORITHMS.ED25519) return unsupported(`verify(${algorithm})`);
  return verifyEd25519(message, signature, publicKey);
}

export function publicKeyMultihash(_publicKey, options = {}) {
  const algorithm = normalizeCryptoAlgorithm(options.algorithm);
  return unsupported(`publicKeyMultihash(${algorithm})`);
}

export function privateKeyMultihash(_privateKey, options = {}) {
  const algorithm = normalizeCryptoAlgorithm(options.algorithm);
  return unsupported(`privateKeyMultihash(${algorithm})`);
}

export function generateSm2KeyPair() {
  return unsupported("generateSm2KeyPair");
}

export function deriveSm2KeyPairFromSeed() {
  return unsupported("deriveSm2KeyPairFromSeed");
}

export function loadSm2KeyPair() {
  return unsupported("loadSm2KeyPair");
}

export function sm2PublicKeyMultihash() {
  return unsupported("sm2PublicKeyMultihash");
}

export function signSm2() {
  return unsupported("signSm2");
}

export function verifySm2() {
  return unsupported("verifySm2");
}

const clearKaigiBlindingV1 = Uint8Array.prototype.fill;

export function generateKaigiBlindingV1() {
  return sampleKaigiBlindingV1((bytes) => {
    globalThis.crypto.getRandomValues(bytes);
  });
}

export function buildKaigiAuthorizationProofV1(options) {
  const blinding = options?.blinding;
  if (blinding instanceof Uint8Array) Reflect.apply(clearKaigiBlindingV1, blinding, [0]);
  return unsupported("buildKaigiAuthorizationProofV1");
}

export function buildKaigiUsageProofV1(options) {
  const blinding = options?.blinding;
  if (blinding instanceof Uint8Array) Reflect.apply(clearKaigiBlindingV1, blinding, [0]);
  return unsupported("buildKaigiUsageProofV1");
}

export function verifyKaigiProofV1() {
  return unsupported("verifyKaigiProofV1");
}

export function deriveConfidentialKeyset() {
  return unsupported("deriveConfidentialKeyset");
}

export function deriveConfidentialKeysetFromHex() {
  return unsupported("deriveConfidentialKeysetFromHex");
}

export function deriveConfidentialOwnerTagV2() {
  return unsupported("deriveConfidentialOwnerTagV2");
}

export function deriveConfidentialDiversifierV2() {
  return unsupported("deriveConfidentialDiversifierV2");
}

export function deriveConfidentialReceiveAddressV2() {
  return unsupported("deriveConfidentialReceiveAddressV2");
}

export function deriveConfidentialNoteV2() {
  return unsupported("deriveConfidentialNoteV2");
}

export function deriveConfidentialNullifierV2() {
  return unsupported("deriveConfidentialNullifierV2");
}

export function isPrivacyNativeAvailable() {
  return false;
}

export function privacyCompiledProfileCatalogV1() {
  return unsupported("privacyCompiledProfileCatalogV1");
}

export function sm2FixtureFromSeed() {
  return unsupported("sm2FixtureFromSeed");
}
