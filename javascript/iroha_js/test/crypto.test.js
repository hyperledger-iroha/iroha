import { kaigiScalarBytesV1, sampleKaigiBlindingV1 } from "../src/kaigiScalarV1.js";
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  CRYPTO_ALGORITHMS,
  _createCryptoApi,
  generateKeyPair,
  normalizeCryptoAlgorithm,
  publicKeyFromPrivate,
  normalizeRecoveryPhrase,
  validateRecoveryPhrase,
  generateRecoveryPhrase,
  entropyToRecoveryPhrase,
  recoveryPhraseToEntropy,
  deriveEd25519SeedFromRecoveryPhrase,
  ed25519SeedToRecoveryPhrase,
  sign,
  verify,
  signEd25519,
  verifyEd25519,
  deriveConfidentialKeyset,
  deriveConfidentialKeysetFromHex,
  ConfidentialMemoKeypairV1,
  CONFIDENTIAL_MEMO_SUITES_V1,
  generateSm2KeyPair,
  deriveSm2KeyPairFromSeed,
  loadSm2KeyPair,
  sm2PublicKeyMultihash,
  signSm2,
  verifySm2,
  KAIGI_EMPTY_ROSTER_ROOT_HEX_V1,
  buildKaigiAuthorizationProofV1,
  buildKaigiUsageProofV1,
  generateKaigiBlindingV1,
  SM2_PRIVATE_KEY_LENGTH,
  SM2_PUBLIC_KEY_LENGTH,
  SM2_SIGNATURE_LENGTH,
  SM2_DEFAULT_DISTINGUISHED_ID,
  sm2FixtureFromSeed,
} from "../src/crypto.js";
import { createNativeRuntime } from "../src/nativeRuntime.js";
import { NetworkId } from "../src/networkId.js";
import { verifyEd25519 as verifyBrowserEd25519 } from "../src/crypto.browser.js";
import { ed25519 } from "@noble/curves/ed25519.js";
import { __resetNativeStateForTests } from "../src/native.js";
import {
  normalizeCryptoAlgorithm as normalizeDistCryptoAlgorithm,
} from "../dist/crypto.js";
import { hasSm2Binding, makeNativeTest, sm2RequiredMethods } from "./helpers/native.js";

const SM2_DISTID = SM2_DEFAULT_DISTINGUISHED_ID;
const SM2_SEED = Buffer.from("11".repeat(32), "hex");
const SM2_MESSAGE = Buffer.from("iroha sm sdk fixture", "utf8");
const SM2_FIXTURE = hasSm2Binding()
  ? sm2FixtureFromSeed(SM2_DISTID, SM2_SEED, SM2_MESSAGE)
  : null;

const MESSAGE = Buffer.from("hyperledger iroha");
const nativeTest = makeNativeTest(test, { require: sm2RequiredMethods });

function cryptoApiWithBinding(binding) {
  return _createCryptoApi(createNativeRuntime(binding));
}

function withNativeDirectory(directory, fn) {
  const previousDirectory = process.env.IROHA_JS_NATIVE_DIR;
  process.env.IROHA_JS_NATIVE_DIR = directory;
  __resetNativeStateForTests();
  try {
    return fn(_createCryptoApi(createNativeRuntime()));
  } finally {
    if (previousDirectory === undefined) {
      delete process.env.IROHA_JS_NATIVE_DIR;
    } else {
      process.env.IROHA_JS_NATIVE_DIR = previousDirectory;
    }
    __resetNativeStateForTests();
  }
}

nativeTest("generateKeyPair defaults to distinct ML-DSA-65 key pairs", () => {
  const kp1 = generateKeyPair();
  const kp2 = generateKeyPair();

  assert.equal(kp1.algorithm, "ml-dsa");
  assert.equal(kp1.publicKey.length, 1952);
  assert.equal(kp1.privateKey.length, 4032);

  assert.equal(kp2.publicKey.length, 1952);
  assert.equal(kp2.privateKey.length, 4032);

  assert.notDeepEqual(kp1.privateKey, kp2.privateKey);
  assert.notDeepEqual(kp1.publicKey, kp2.publicKey);
  const signature = sign(MESSAGE, kp1.privateKey);
  assert.equal(verify(MESSAGE, signature, kp1.publicKey), true);
  assert.equal(verify(MESSAGE, signature, kp2.publicKey), false);
});

nativeTest("default ML-DSA-65 generation is deterministic with a seed", () => {
  const seed = Buffer.alloc(32, 0x11);
  const kp1 = generateKeyPair({ seed });
  const kp2 = generateKeyPair({ seed });

  assert.deepEqual(kp1.privateKey, kp2.privateKey);
  assert.deepEqual(kp1.publicKey, kp2.publicKey);
  assert.deepEqual(kp1.publicKey, publicKeyFromPrivate(kp1.privateKey));
});

test("generateKeyPair rejects non-32-byte seed material", () => {
  assert.throws(
    () => generateKeyPair({ seed: Buffer.from("short seed") }),
    /seed must be exactly 32 bytes/,
  );
  for (const seed of [null, "", 0, false]) {
    assert.throws(
      () => generateKeyPair({ seed }),
      /seed must be a Buffer, string, or ArrayBuffer view|seed must be exactly 32 bytes/,
    );
  }
});

test("Ed25519 key generation and derivation remain available without the native host", () => {
  const seed = Buffer.from(Array.from({ length: 32 }, (_, index) => index + 1));
  const crypto = cryptoApiWithBinding(Object.create(null));
  const generated = crypto.generateKeyPair({ algorithm: "ed25519", seed });
  const expectedPublicKey = Buffer.from(ed25519.getPublicKey(seed));

  assert.deepEqual(crypto.supportedCryptoAlgorithms(), ["ed25519"]);
  assert.throws(() => crypto.generateKeyPair(), /requires the iroha_js_host native binding/);
  assert.equal(generated.algorithm, "ed25519");
  assert.deepEqual(generated.privateKey, seed);
  assert.deepEqual(generated.publicKey, expectedPublicKey);
  assert.deepEqual(crypto.publicKeyFromPrivate(seed, { algorithm: "ed25519" }), expectedPublicKey);
  assert.deepEqual(
    crypto.publicKeyFromPrivate(Buffer.concat([seed, expectedPublicKey]), { algorithm: "ed25519" }),
    expectedPublicKey,
  );

  const signature = signEd25519(MESSAGE, generated.privateKey);
  assert.equal(verifyEd25519(MESSAGE, signature, generated.publicKey), true);
  assert.throws(
    () =>
      crypto.publicKeyFromPrivate(
        Buffer.concat([seed, Buffer.alloc(32, 0xff)]),
        { algorithm: "ed25519" },
      ),
    /mismatched public key/u,
  );
});

test("missing native files use the portable Ed25519 path", () => {
  const directory = mkdtempSync(join(tmpdir(), "iroha-js-missing-native-"));
  try {
    withNativeDirectory(directory, (crypto) => {
      const seed = Buffer.alloc(32, 0x5a);
      const generated = crypto.generateKeyPair({ algorithm: "ed25519", seed });
      assert.deepEqual(generated.publicKey, Buffer.from(ed25519.getPublicKey(seed)));
      assert.deepEqual(crypto.publicKeyFromPrivate(seed, { algorithm: "ed25519" }), generated.publicKey);
    });
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("a present native file with a bad checksum never falls back", () => {
  const directory = mkdtempSync(join(tmpdir(), "iroha-js-invalid-native-"));
  try {
    writeFileSync(join(directory, "iroha_js_host.node"), "not-a-native-addon");
    writeFileSync(
      join(directory, "iroha_js_host.checksums.json"),
      `${JSON.stringify({
        entries: {
          [`${process.platform}-${process.arch}`]: {
            sha256: "0".repeat(64),
            build_execution_policy: "trusted-local-cargo-v1",
            build_provenance_version: 4,
            source_git_revision: "a".repeat(40),
            source_tree_clean: true,
            source_tree_sha256: "b".repeat(64),
            ...(process.platform === "darwin" ? { macos_build: {
              sdk_root: "/opt/iroha/test/MacOSX26.5.sdk",
              sdk_version: "26.5",
              sdk_settings_sha256: "c".repeat(64),
              deployment_target: "11.0",
              clang_path: "/opt/iroha/test/bin/clang",
              clang_version: "Apple clang version 21.0.0 (fixture)",
              linker_path: "/opt/iroha/test/bin/ld",
              linker_version: "@(#)PROGRAM:ld PROJECT:ld-27037.1",
            } } : {}),
          },
        },
      })}\n`,
    );
    withNativeDirectory(directory, (crypto) => {
      assert.throws(
        () => crypto.generateKeyPair({ seed: Buffer.alloc(32, 0x5b) }),
        /checksum mismatch/u,
      );
      assert.throws(
        () => crypto.publicKeyFromPrivate(Buffer.alloc(32, 0x5b)),
        /checksum mismatch/u,
      );
      assert.throws(
        () => crypto.supportedCryptoAlgorithms(),
        /checksum mismatch/u,
      );
      assert.throws(
        () => crypto.isPrivacyNativeAvailable(),
        /checksum mismatch/u,
      );
    });
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("signEd25519 and verifyEd25519 round-trip", () => {
  const seed = Buffer.from(Array.from({ length: 32 }, (_, i) => i));
  const { privateKey, publicKey } = generateKeyPair({ algorithm: "ed25519", seed });
  const signature = signEd25519(MESSAGE, privateKey);

  assert.equal(signature.length, 64);
  assert.equal(verifyEd25519(MESSAGE, signature, publicKey), true);
  assert.equal(verifyEd25519(Buffer.from("other"), signature, publicKey), false);
  assert.equal(verifyBrowserEd25519(MESSAGE, signature, publicKey), true);
});

test("Ed25519 verification matches Rust strict rejection semantics", () => {
  const message = Buffer.from(
    "e249bef6c1b5202881c8996347ee0e7c5a65aa8078c5d7848d004781b0cf79e3",
    "hex",
  );
  const publicKey = Buffer.from(
    "48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd",
    "hex",
  );
  const mixedTorsion = Buffer.from(
    "88fc2ecb6b72920cf6476056977d8dde846c8fc3b180ea9dc3973a1d0f2d0fb3eda13e150fc47692e90dd4a773d83dfaf454c7d0de9af8e68c5fbbd503f6a10c",
    "hex",
  );
  assert.equal(ed25519.verify(mixedTorsion, message, publicKey, { zip215: false }), true);
  assert.equal(verifyEd25519(message, mixedTorsion, publicKey), false);
  assert.equal(verifyBrowserEd25519(message, mixedTorsion, publicKey), false);

  const seed = Buffer.alloc(32, 0x31);
  const ordinaryPublicKey = Buffer.from(ed25519.getPublicKey(seed));
  const ordinary = Buffer.from(ed25519.sign(message, seed));
  assert.equal(verifyEd25519(message, ordinary, ordinaryPublicKey), true);
  assert.equal(verifyBrowserEd25519(message, ordinary, ordinaryPublicKey), true);

  const scalarAtOrder = Buffer.alloc(32);
  let order = ed25519.Point.Fn.ORDER;
  for (let index = 0; index < scalarAtOrder.length; index += 1) {
    scalarAtOrder[index] = Number(order & 0xffn);
    order >>= 8n;
  }
  const scalarOverflow = Buffer.concat([ordinary.subarray(0, 32), scalarAtOrder]);
  const smallOrderR = Buffer.concat([
    Buffer.from("01" + "00".repeat(31), "hex"),
    ordinary.subarray(32),
  ]);
  const nonCanonicalR = Buffer.concat([
    Buffer.from("ed" + "ff".repeat(30) + "7f", "hex"),
    ordinary.subarray(32),
  ]);
  for (const invalid of [scalarOverflow, smallOrderR, nonCanonicalR]) {
    assert.equal(verifyEd25519(message, invalid, ordinaryPublicKey), false);
    assert.equal(verifyBrowserEd25519(message, invalid, ordinaryPublicKey), false);
  }
  assert.equal(verifyEd25519(message, ordinary, Buffer.alloc(32, 0x02)), false);
  assert.equal(verifyBrowserEd25519(message, ordinary, Buffer.alloc(32, 0x02)), false);
});

test("publicKeyFromPrivate round-trips generated keys", () => {
  const seed = Buffer.alloc(32, 0x22);
  const { publicKey, privateKey } = generateKeyPair({ algorithm: "ed25519", seed });

  const derivedFromPrivate = publicKeyFromPrivate(privateKey, { algorithm: "ed25519" });
  const derivedFromKeypair = publicKeyFromPrivate(Buffer.concat([privateKey, publicKey]), { algorithm: "ed25519" });

  assert.deepEqual(derivedFromPrivate, publicKey);
  assert.deepEqual(derivedFromKeypair, publicKey);
});

test("invalid key lengths throw helpful errors", () => {
  assert.throws(
    () => publicKeyFromPrivate(Buffer.alloc(10), { algorithm: "ed25519" }),
    /(payload size is incorrect|private key must be 32-byte seed)/,
  );
  const seed = Buffer.alloc(32, 0x33);
  const { privateKey } = generateKeyPair({ algorithm: "ed25519", seed });
  const mismatched = Buffer.concat([privateKey, Buffer.alloc(32, 0x00)]);
  assert.throws(() => publicKeyFromPrivate(mismatched, { algorithm: "ed25519" }), /mismatched public key/);
  assert.throws(() => verifyEd25519(MESSAGE, Buffer.alloc(64), Buffer.alloc(10)), /public key must be 32 bytes/);
});

test("recovery phrase helpers export Ed25519 seeds as reversible 24-word phrases", () => {
  const seed = Buffer.from(Array.from({ length: 32 }, (_, index) => index));
  const publicKey = Buffer.from(ed25519.getPublicKey(seed));
  const recovery = ed25519SeedToRecoveryPhrase(Buffer.concat([seed, publicKey]));

  assert.equal(recovery.wordCount, 24);
  assert.equal(recovery.words.length, 24);
  assert.equal(recovery.phrase, recovery.words.join(" "));
  assert.equal(validateRecoveryPhrase(recovery.phrase), true);
  assert.deepEqual(recoveryPhraseToEntropy(recovery.phrase), seed);
  assert.deepEqual(deriveEd25519SeedFromRecoveryPhrase(recovery.phrase), seed);
  assert.deepEqual(normalizeRecoveryPhrase(`  ${recovery.phrase.toUpperCase().replaceAll(" ", "  ")}  `), recovery);
});

test("recovery phrase helpers generate and derive 12-word phrases", () => {
  const recovery = entropyToRecoveryPhrase(Buffer.alloc(16, 7));
  const entropy = recoveryPhraseToEntropy(recovery.phrase);
  const seed = deriveEd25519SeedFromRecoveryPhrase(recovery.phrase);

  assert.equal(recovery.wordCount, 12);
  assert.equal(recovery.words.length, 12);
  assert.equal(entropy.length, 16);
  assert.equal(seed.length, 32);
  assert.equal(
    seed.toString("hex"),
    "d761d406af2a4a5a15f67c924378ed88d1f85c13f1a37fc7366f59789b3bcd65",
  );
  assert.notDeepEqual(seed, entropy);
  assert.equal(validateRecoveryPhrase(recovery.phrase), true);
});

test("Node recovery phrase generation does not require global Web Crypto", () => {
  const cryptoDescriptor = Object.getOwnPropertyDescriptor(globalThis, "crypto");
  try {
    Object.defineProperty(globalThis, "crypto", {
      configurable: true,
      value: undefined,
    });
    const recovery = generateRecoveryPhrase(12);
    assert.equal(recovery.wordCount, 12);
    assert.equal(validateRecoveryPhrase(recovery.phrase), true);
  } finally {
    if (cryptoDescriptor) {
      Object.defineProperty(globalThis, "crypto", cryptoDescriptor);
    } else {
      delete globalThis.crypto;
    }
  }
});

test("recovery phrase helpers reject malformed phrases and entropy", () => {
  const entropy = Buffer.alloc(16, 7);
  const recovery = entropyToRecoveryPhrase(entropy);
  const tamperedWords = [...recovery.words];
  tamperedWords[0] = "abandon";
  const tampered = tamperedWords.join(" ");

  assert.equal(recovery.wordCount, 12);
  assert.deepEqual(recoveryPhraseToEntropy(recovery.phrase), entropy);
  assert.equal(validateRecoveryPhrase(tampered), false);
  assert.throws(() => normalizeRecoveryPhrase(tampered), /checksum or word list/);
  assert.throws(() => normalizeRecoveryPhrase("abandon ".repeat(11)), /12 or 24 words/);
  assert.throws(() => entropyToRecoveryPhrase(Buffer.alloc(20)), /16 or 32 bytes/);
  assert.throws(() => generateRecoveryPhrase(15), /12 or 24/);
  assert.throws(() => ed25519SeedToRecoveryPhrase(Buffer.alloc(31)), /32-byte seed or 64-byte seed\+public/);
});

test("crypto algorithm labels cover every known Rust signing algorithm", () => {
  const knownAlgorithms = Object.values(CRYPTO_ALGORITHMS);
  assert.deepEqual(new Set(knownAlgorithms), new Set([
    "ed25519",
    "secp256k1",
    "bls_normal",
    "bls_small",
    "ml-dsa",
    "ml-dsa-87",
    "aigis-sig2-sm3",
    "gost3410-2012-256-paramset-a",
    "gost3410-2012-256-paramset-b",
    "gost3410-2012-256-paramset-c",
    "gost3410-2012-512-paramset-a",
    "gost3410-2012-512-paramset-b",
    "sm2",
  ]));
  for (const algorithm of knownAlgorithms) {
    assert.equal(normalizeCryptoAlgorithm(algorithm), algorithm);
  }
});

test("crypto algorithm labels reject every noncanonical alias and Unicode confusable", () => {
  for (const [label, normalize] of [
    ["src", normalizeCryptoAlgorithm],
    ["dist", normalizeDistCryptoAlgorithm],
  ]) {
    for (const algorithm of [
      null,
      "",
      "unknown",
      "ed",
      "eddsa",
      "ed-25519",
      "secp",
      "secpk1",
      "mldsa65",
      "ML-DSA-65",
      "ML_DSA_65",
      "ML_DSA-65",
      "bls-small",
      "GOST3410-2012-512-PARAMSET-B",
      "gost256a",
      " ed25519",
      "ed25519 ",
      "\u00A0ed25519",
      "ed25519\u00A0",
      "\u2003ed25519",
      "ed25519\u2003",
      "ed 25519",
      "ed\t25519",
      "ed.25519",
      "ed/25519",
      "ed@25519",
      "ed#25519",
      "ed\u200B25519",
      "\u0435d25519",
      "secp256\u212A1",
      "ml\uFF0Ddsa",
      "mldsa44",
      "MLDSA44",
      "MLDSA87",
      "ML-DSA-44",
      "ML_DSA_87",
      "Ml.DsA/44",
      "ML-DSA-4-4",
      "ML-DSA-４４",
      "ML-DSA-８７",
      "gost3410-2012-512-paramset-\u0432",
    ]) {
      assert.throws(
        () => normalize(algorithm),
        /unsupported crypto algorithm/,
        `${label} must reject ${algorithm}`,
      );
    }
  }
});

test("Aigis-Sig2-SM3 signs and verifies the PQMagic reference fixture", () => {
  const fixture = readFileSync(new URL(
    "../../../crates/iroha_aigis/tests/fixtures/empty-context.bin", import.meta.url,
  ));
  const publicKey = fixture.subarray(0, 1312);
  const signature = fixture.subarray(1312);
  const seed = Buffer.from(Array.from({ length: 32 }, (_, i) => i));
  const message = Buffer.from("Iroha Aigis-Sig2 SM3");
  const options = { algorithm: CRYPTO_ALGORITHMS.AIGIS_SIG2_SM3 };

  assert.deepEqual(publicKeyFromPrivate(seed, options), publicKey);
  assert.deepEqual(sign(message, seed, options), signature);
  assert.equal(verify(message, signature, publicKey, options), true);
  assert.equal(verify(Buffer.alloc(0), signature, publicKey, options), false);
});

test("generic crypto helpers delegate non-Ed25519 algorithms to native binding", () => {
  const privateKey = Buffer.from("native-private");
  const publicKey = Buffer.from("native-public");
  const signature = Buffer.from("native-signature");
  const binding = {
    supportedCryptoAlgorithms: () => ["ed25519", "gost3410-2012-256-paramset-a"],
    cryptoKeypair: (algorithm, seed) => {
      assert.equal(algorithm, "gost3410-2012-256-paramset-a");
      assert.deepEqual(Buffer.from(seed), Buffer.alloc(32, 0x73));
      return { algorithm, privateKey, publicKey };
    },
    cryptoKeypairFromPrivate: (algorithm, rawPrivateKey) => {
      assert.equal(algorithm, "gost3410-2012-256-paramset-a");
      assert.deepEqual(Buffer.from(rawPrivateKey), privateKey);
      return { algorithm, privateKey, publicKey };
    },
    cryptoPublicKeyFromPrivate: (algorithm, rawPrivateKey) => {
      assert.equal(algorithm, "gost3410-2012-256-paramset-a");
      assert.deepEqual(Buffer.from(rawPrivateKey), privateKey);
      return publicKey;
    },
    cryptoSign: (algorithm, rawPrivateKey, message) => {
      assert.equal(algorithm, "gost3410-2012-256-paramset-a");
      assert.deepEqual(Buffer.from(rawPrivateKey), privateKey);
      assert.deepEqual(Buffer.from(message), MESSAGE);
      return signature;
    },
    cryptoVerify: (algorithm, rawPublicKey, message, rawSignature) => {
      assert.equal(algorithm, "gost3410-2012-256-paramset-a");
      assert.deepEqual(Buffer.from(rawPublicKey), publicKey);
      assert.deepEqual(Buffer.from(message), MESSAGE);
      assert.deepEqual(Buffer.from(rawSignature), signature);
      return true;
    },
    cryptoPublicKeyMultihash: (algorithm, rawPublicKey) => {
      assert.equal(algorithm, "gost3410-2012-256-paramset-a");
      assert.deepEqual(Buffer.from(rawPublicKey), publicKey);
      return "gost-pub-mh";
    },
    cryptoPrivateKeyMultihash: (algorithm, rawPrivateKey) => {
      assert.equal(algorithm, "gost3410-2012-256-paramset-a");
      assert.deepEqual(Buffer.from(rawPrivateKey), privateKey);
      return "gost-priv-mh";
    },
  };

  const crypto = cryptoApiWithBinding(binding);
  assert.deepEqual(crypto.supportedCryptoAlgorithms(), [
    "ed25519",
    "gost3410-2012-256-paramset-a",
  ]);
  const algorithm = "gost3410-2012-256-paramset-a";
  const keyPair = crypto.generateKeyPair({ algorithm, seed: Buffer.alloc(32, 0x73) });
  assert.equal(keyPair.algorithm, "gost3410-2012-256-paramset-a");
  assert.deepEqual(keyPair.privateKey, privateKey);
  assert.deepEqual(keyPair.publicKey, publicKey);
  assert.equal(keyPair.distid, null);
  assert.deepEqual(crypto.loadKeyPair(privateKey, { algorithm }).publicKey, publicKey);
  assert.deepEqual(crypto.publicKeyFromPrivate(privateKey, { algorithm }), publicKey);
  assert.deepEqual(crypto.sign(MESSAGE, privateKey, { algorithm }), signature);
  assert.equal(crypto.verify(MESSAGE, signature, publicKey, { algorithm }), true);
  assert.equal(crypto.publicKeyMultihash(publicKey, { algorithm }), "gost-pub-mh");
  assert.equal(crypto.privateKeyMultihash(privateKey, { algorithm }), "gost-priv-mh");
});

test("runtime-bound crypto APIs isolate parallel clients and snapshot nested dependencies", async () => {
  const suite = CONFIDENTIAL_MEMO_SUITES_V1.ML_KEM_768_XCHACHA20_POLY1305;
  const makeBinding = (marker) => ({
    marker,
    ed25519PublicKeyFromPrivate() {
      return Buffer.alloc(32, this.marker);
    },
    generateConfidentialMemoKeypairV1(receivedSuite) {
      return {
        suite: receivedSuite,
        publicKey: Buffer.alloc(1184, this.marker),
        secretKey: Buffer.alloc(2400, this.marker),
      };
    },
    openConfidentialMemoV1(receivedSuite, secretKey, envelope) {
      assert.equal(receivedSuite, suite);
      assert.equal(secretKey[0], this.marker);
      assert.equal(envelope[0], 0x7a);
      return Buffer.from([this.marker]);
    },
  });
  const bindingA = makeBinding(0x11);
  const apiA = cryptoApiWithBinding(bindingA);
  const apiB = cryptoApiWithBinding(makeBinding(0x22));

  bindingA.marker = 0xee;
  bindingA.ed25519PublicKeyFromPrivate = () => Buffer.alloc(32, 0xee);
  bindingA.openConfidentialMemoV1 = () => Buffer.from([0xee]);

  assert.equal(Object.isFrozen(apiA), true);
  assert.equal(Object.isFrozen(apiB), true);
  const seed = Buffer.alloc(32, 0x5c);
  const [loadedA, loadedB] = await Promise.all([
    Promise.resolve().then(() => apiA.loadKeyPair(seed, { algorithm: "ed25519" })),
    Promise.resolve().then(() => apiB.loadKeyPair(seed, { algorithm: "ed25519" })),
  ]);
  assert.deepEqual(loadedA.publicKey, Buffer.alloc(32, 0x11));
  assert.deepEqual(loadedB.publicKey, Buffer.alloc(32, 0x22));

  const keypairA = apiA.generateConfidentialMemoKeypairV1({ suite });
  const keypairB = apiB.generateConfidentialMemoKeypairV1({ suite });
  const [openedA, openedB] = await Promise.all([
    Promise.resolve().then(() => keypairA.open(Buffer.from([0x7a]))),
    Promise.resolve().then(() => keypairB.open(Buffer.from([0x7a]))),
  ]);
  assert.deepEqual(openedA, Buffer.from([0x11]));
  assert.deepEqual(openedB, Buffer.from([0x22]));
});

nativeTest("generateSm2KeyPair produces valid keys and signatures", () => {
  const pair = generateSm2KeyPair();
  const message = Buffer.from("node sm2 smoke test");

  assert.equal(pair.algorithm, "sm2");
  assert.equal(pair.distid, SM2_DEFAULT_DISTINGUISHED_ID);
  assert.equal(pair.publicKey.length, SM2_PUBLIC_KEY_LENGTH);
  assert.equal(pair.privateKey.length, SM2_PRIVATE_KEY_LENGTH);

  const signature = signSm2(message, pair.privateKey, pair.distid);
  assert.equal(signature.length, SM2_SIGNATURE_LENGTH);
  assert.equal(verifySm2(message, signature, pair.publicKey, pair.distid), true);
  assert.equal(verifySm2(Buffer.from("tampered"), signature, pair.publicKey, pair.distid), false);
  assert.match(sm2PublicKeyMultihash(pair.publicKey, pair.distid), /^8626/i);
});

nativeTest("deriveSm2KeyPairFromSeed matches fixture data", () => {
  const seed = Buffer.from(SM2_FIXTURE.seedHex, "hex");
  const message = Buffer.from(SM2_FIXTURE.messageHex, "hex");
  const pair = deriveSm2KeyPairFromSeed(seed, SM2_FIXTURE.distid);

  assert.equal(pair.distid, SM2_FIXTURE.distid);
  assert.equal(pair.privateKey.toString("hex").toUpperCase(), SM2_FIXTURE.privateKeyHex);
  assert.equal(pair.publicKey.toString("hex").toUpperCase(), SM2_FIXTURE.publicKeySec1Hex);
  assert.equal(
    sm2PublicKeyMultihash(pair.publicKey, pair.distid),
    SM2_FIXTURE.publicKeyMultihash,
  );

  const signature = signSm2(message, pair.privateKey, pair.distid);
  assert.equal(signature.toString("hex").toUpperCase(), SM2_FIXTURE.signature);
  assert.equal(verifySm2(message, signature, pair.publicKey, pair.distid), true);
});

nativeTest("loadSm2KeyPair round-trips private key material", () => {
  const seed = Buffer.from(SM2_FIXTURE.seedHex, "hex");
  const derived = deriveSm2KeyPairFromSeed(seed, SM2_FIXTURE.distid);
  const loaded = loadSm2KeyPair(derived.privateKey, derived.distid);
  assert.equal(loaded.distid, derived.distid);
  assert.deepEqual(loaded.publicKey, derived.publicKey);
  assert.deepEqual(loaded.privateKey, derived.privateKey);
});

nativeTest("sm2 helpers validate input lengths", () => {
  const message = Buffer.alloc(16, 0xab);
  assert.throws(() => loadSm2KeyPair(Buffer.alloc(10)), /sm2 private key must be 32 bytes/);
  assert.throws(() => sm2PublicKeyMultihash(Buffer.alloc(10)), /sm2 public key must be 65 bytes/);
  assert.throws(() => signSm2(message, Buffer.alloc(10)), /sm2 private key must be 32 bytes/);
  assert.throws(
    () => verifySm2(message, Buffer.alloc(10), Buffer.alloc(SM2_PUBLIC_KEY_LENGTH)),
    /sm2 signature must be 64 bytes/,
  );
  assert.throws(
    () => verifySm2(message, Buffer.alloc(SM2_SIGNATURE_LENGTH), Buffer.alloc(10)),
    /sm2 public key must be 65 bytes/,
  );
});

test("deriveConfidentialKeyset matches canonical vectors", () => {
  const seed = Buffer.alloc(32, 0x42);
  const keyset = deriveConfidentialKeyset(seed);
  assert.equal(keyset.skSpendHex, "42".repeat(32));
  assert.equal(
    keyset.nkHex,
    "cb7149cc545b97fe5ab1ffe85550f9b0146f3dbff7cf9d2921b9432b641bf0dc",
  );
  assert.equal(
    keyset.ivkHex,
    "fc0f3bf333d454923522f723ef589e0ca31ac1206724b1cd607e41ef0d4230f7",
  );
  assert.equal(
    keyset.ovkHex,
    "5dc50806af739fa5577484268fd77c4e2345c70dae5b55a132b4f9b1a3e00c4c",
  );
  assert.equal(
    keyset.fvkHex,
    "9a0fe79f768aeb440e07751dbddfa17ac97cbf21f3e79c2e0206e56b3c2629af",
  );
  assert.deepEqual(keyset.asHex(), {
    skSpend: keyset.skSpendHex,
    nk: keyset.nkHex,
    ivk: keyset.ivkHex,
    ovk: keyset.ovkHex,
    fvk: keyset.fvkHex,
  });

  const fromHex = deriveConfidentialKeysetFromHex("42".repeat(32));
  assert.deepEqual(fromHex.skSpend, keyset.skSpend);
  assert.equal(fromHex.nkHex, keyset.nkHex);
});

test("deriveConfidentialKeyset validates input", () => {
  assert.throws(() => deriveConfidentialKeyset(Buffer.alloc(2)), /32 bytes/);
  assert.throws(
    () => deriveConfidentialKeysetFromHex(` ${"42".repeat(32)}`),
    /spendKeyHex must not contain surrounding whitespace/,
  );
  assert.throws(() => deriveConfidentialKeysetFromHex("ab"), /64 hex characters/);
  assert.throws(() => deriveConfidentialKeysetFromHex("zz".repeat(32)), /valid hex/);
});

test("deriveConfidentialKeyset delegates to native binding when available", () => {
  const seed = Buffer.alloc(32, 0x01);
  const expected = {
    sk_spend: Buffer.from(seed),
    nk: Buffer.alloc(32, 0x02),
    ivk: Buffer.alloc(32, 0x03),
    ovk: Buffer.alloc(32, 0x04),
    fvk: Buffer.alloc(32, 0x05),
  };

  const crypto = cryptoApiWithBinding({ deriveConfidentialKeyset: () => expected });
  const keyset = crypto.deriveConfidentialKeyset(seed);
  assert.deepEqual(keyset.skSpend, expected.sk_spend);
  assert.equal(keyset.nkHex, expected.nk.toString("hex"));
});

test("confidential memo SDK keeps ML-KEM secrets behind a typed destroyable keypair", () => {
  const suite = CONFIDENTIAL_MEMO_SUITES_V1.ML_KEM_768_XCHACHA20_POLY1305;
  const calls = [];
  const binding = {
    generateConfidentialMemoKeypairV1(receivedSuite) {
      calls.push(["generate", receivedSuite]);
      return {
        suite: receivedSuite,
        publicKey: Buffer.alloc(1184, 0x41),
        secretKey: Buffer.alloc(2400, 0x42),
      };
    },
    sealConfidentialMemoV1(receivedSuite, recipients, plaintext) {
      calls.push(["seal", receivedSuite, recipients, Buffer.from(plaintext)]);
      return Buffer.from("495248434d31a55a", "hex");
    },
    openConfidentialMemoV1(receivedSuite, secretKey, envelope) {
      calls.push([
        "open",
        receivedSuite,
        Buffer.from(secretKey),
        Buffer.from(envelope),
      ]);
      return Buffer.from("opened memo");
    },
  };

  const crypto = cryptoApiWithBinding(binding);
  const keypair = crypto.generateConfidentialMemoKeypairV1({ suite });
  assert.ok(keypair instanceof ConfidentialMemoKeypairV1);
  assert.equal("secretKey" in keypair, false);
  assert.equal(keypair.publicKey.length, 1184);
  const envelope = crypto.sealConfidentialMemoV1({
    suite,
    recipients: [keypair],
    plaintext: Buffer.from("memo"),
  });
  assert.equal(envelope.toString("hex"), "495248434d31a55a");
  assert.equal(
    crypto.openConfidentialMemoV1({ keypair, envelope }).toString(),
    "opened memo",
  );
  assert.equal(keypair.open(envelope).toString(), "opened memo");
  keypair.destroy();
  assert.equal(keypair.destroyed, true);
  assert.throws(() => keypair.publicKey, /has been destroyed/u);
  assert.throws(() => keypair.open(envelope), /has been destroyed/u);

  assert.deepEqual(calls[0], ["generate", suite]);
  assert.equal(calls[1][0], "seal");
  assert.equal(calls[1][2].length, 1);
  assert.equal(calls[1][2][0].length, 1184);
  assert.equal(calls[2][0], "open");
  assert.equal(calls[2][2].length, 2400);
});

test("confidential memo SDK rejects aliases, mixed suites, and raw secret keys", () => {
  const suite = CONFIDENTIAL_MEMO_SUITES_V1.ML_KEM_768_XCHACHA20_POLY1305;
  const binding = {
    generateConfidentialMemoKeypairV1(receivedSuite) {
      return {
        suite: receivedSuite,
        publicKey: Buffer.alloc(1184, 1),
        secretKey: Buffer.alloc(2400, 2),
      };
    },
    sealConfidentialMemoV1() {
      throw new Error("must not dispatch invalid input");
    },
    openConfidentialMemoV1() {
      throw new Error("must not dispatch invalid input");
    },
  };
  const crypto = cryptoApiWithBinding(binding);
  assert.throws(
    () => crypto.generateConfidentialMemoKeypairV1({ suite, version: 1 }),
    /unknown field version/u,
  );
  const keypair = crypto.generateConfidentialMemoKeypairV1({ suite });
  assert.throws(
    () => crypto.sealConfidentialMemoV1({
      suite,
      recipients: [{
        suite: CONFIDENTIAL_MEMO_SUITES_V1.ML_KEM_1024_XCHACHA20_POLY1305,
        publicKey: Buffer.alloc(1568, 3),
      }],
      plaintext: Buffer.from("memo"),
    }),
    /does not match the memo suite/u,
  );
  assert.throws(
    () => crypto.openConfidentialMemoV1({
      keypair: { suite, secretKey: Buffer.alloc(2400, 2) },
      envelope: Buffer.alloc(1),
    }),
    /live ConfidentialMemoKeypairV1/u,
  );
  keypair.destroy();
});

test("deriveConfidentialNullifierV2 binds the exact NetworkId bytes", () => {
  const firstNetworkId = NetworkId.fromBytes(Buffer.alloc(32, 0x11));
  const secondNetworkId = NetworkId.fromBytes(Buffer.alloc(32, 0x13));
  const calls = [];
  const binding = {
    deriveConfidentialNullifierV2: (...args) => {
      calls.push(args);
      return Buffer.alloc(32, 0x61);
    },
  };
  const input = {
    assetDefinitionId: "xor#sora",
    spendKey: Buffer.alloc(32, 0x21),
    rhoHex: "31".repeat(32),
  };

  const crypto = cryptoApiWithBinding(binding);
  crypto.deriveConfidentialNullifierV2({ ...input, networkId: firstNetworkId });
  crypto.deriveConfidentialNullifierV2({ ...input, networkId: secondNetworkId });
  assert.throws(
    () => crypto.deriveConfidentialNullifierV2({ ...input, networkId: "sora" }),
    /networkId must be a NetworkId/u,
  );

  assert.deepEqual(calls[0][0], Buffer.from(firstNetworkId.toBytes()));
  assert.deepEqual(calls[1][0], Buffer.from(secondNetworkId.toBytes()));
  assert.notDeepEqual(calls[0][0], calls[1][0]);
});

function kaigiAuthorizationInputV1() {
  return {
    networkId: NetworkId.fromBytes(Buffer.alloc(32, 0x13)),
    callId: { domainId: "wonderland", callName: "full-authorization" },
    hostId: "complete-canonical-host", subjectId: "complete-canonical-subject",
    participationSequence: 0xffff_ffff_ffff_ffffn, action: "leave",
    activeCommitment: Buffer.alloc(32, 1), blinding: Buffer.alloc(32, 0x11),
  };
}

function kaigiAuthorizationResultV1(root) {
  return {commitment: Buffer.alloc(32, 1), nullifier: Buffer.alloc(32, 2),
    authorization: Buffer.alloc(32, 3), preRosterRoot: Buffer.from(root), proof: Buffer.from([1, 2, 3])};
}

test("generateKaigiBlindingV1 samples distinct canonical nonzero scalars", () => {
  const first = generateKaigiBlindingV1();
  const second = generateKaigiBlindingV1();
  assert.equal(first.length, 32);
  assert.notDeepEqual(first, second);
  for (const blinding of [first, second]) {
    assert.deepEqual(kaigiScalarBytesV1(blinding, "blinding"), blinding);
    assert.ok(blinding.some((byte) => byte !== 0));
  }
});

test("sampleKaigiBlindingV1 rejects zero and out-of-field draws and reports a broken source", () => {
  let draws = 0;
  const sampled = sampleKaigiBlindingV1((bytes) => {
    draws += 1;
    // Zero, then the masked all-ones value above the modulus, then a valid scalar.
    bytes.fill(draws === 1 ? 0 : draws === 2 ? 0xff : 0x11);
  });
  assert.equal(draws, 3);
  assert.deepEqual(sampled, new Uint8Array(32).fill(0x11));
  assert.throws(
    () => sampleKaigiBlindingV1((bytes) => bytes.fill(0)),
    /never produced a canonical nonzero Kaigi scalar/u,
  );
});

test("the public empty roster root is the exact marked hash a private create must bind", () => {
  assert.match(KAIGI_EMPTY_ROSTER_ROOT_HEX_V1, /^[0-9a-f]{64}$/u);
  assert.equal(Number.parseInt(KAIGI_EMPTY_ROSTER_ROOT_HEX_V1.slice(-2), 16) & 1, 1);
});

test("final Kaigi authorization preserves complete context and bigint and consumes the supplied view", () => {
  const input = kaigiAuthorizationInputV1();
  const owner = Buffer.alloc(40, 0x11);
  input.blinding = owner.subarray(4, 36);
  let calls = 0;
  const crypto = cryptoApiWithBinding({buildKaigiAuthorizationProofV1: (...args) => {
    calls += 1;
    assert.deepEqual(Buffer.from(args[0]), Buffer.from(input.networkId.toBytes()));
    assert.deepEqual(args.slice(1, 7), [input.callId.domainId, input.callId.callName,
      input.hostId, input.subjectId, input.participationSequence, input.action]);
    assert.deepEqual(args[7], input.activeCommitment);
    assert.deepEqual(args[8], Buffer.alloc(0));
    assert.strictEqual(args[9], input.blinding);
    assert.deepEqual(args[9], Buffer.alloc(32, 0x11));
    return kaigiAuthorizationResultV1(args[7]);
  }});
  const result = crypto.buildKaigiAuthorizationProofV1(input);
  assert.equal(calls, 1);
  assert.deepEqual(input.blinding, Buffer.alloc(32));
  assert.deepEqual(owner.subarray(0, 4), Buffer.alloc(4, 0x11));
  assert.deepEqual(owner.subarray(36), Buffer.alloc(4, 0x11));
  assert.deepEqual(result.authorization, Buffer.alloc(32, 3));
  assert.equal(typeof buildKaigiAuthorizationProofV1, "function");
  assert.equal("buildKaigiRosterJoinProof" in crypto, false);
});

test("Kaigi join omits global state and host end requires the whole roster", () => {
  const { activeCommitment: _stored, ...input } = kaigiAuthorizationInputV1();
  const crypto = cryptoApiWithBinding({buildKaigiAuthorizationProofV1: (...args) => {
    assert.equal(args[7].length, args[6] === "join" ? 0 : 32);
    assert.equal(args[8].length, args[6] === "hostEnd" ? 32 : 0);
    return kaigiAuthorizationResultV1(Buffer.alloc(32, 3));
  }});
  const joined = crypto.buildKaigiAuthorizationProofV1({...input, action: "join"});
  assert.deepEqual(joined.preRosterRoot, Buffer.alloc(32, 3));
  const hostEnd = {...input, participationSequence: 0n, subjectId: input.hostId, action: "hostEnd"};
  const hostCommitment = Buffer.alloc(32, 1);
  assert.throws(() => crypto.buildKaigiAuthorizationProofV1({...hostEnd, hostCommitment}), /preRosterRoot/u);
  assert.throws(() => crypto.buildKaigiAuthorizationProofV1({...hostEnd, hostCommitment, preRosterRoot: Buffer.alloc(32, 1)}), /inconsistent/u);
  assert.throws(() => crypto.buildKaigiAuthorizationProofV1({...input, action: "leave"}), /activeCommitment/u);
});

test("Kaigi host end takes the stored host commitment and no other action does", () => {
  const { activeCommitment: _stored, ...input } = kaigiAuthorizationInputV1();
  const root = Buffer.alloc(32, 3);
  const end = {...input, participationSequence: 0n, subjectId: input.hostId, action: "hostEnd", preRosterRoot: root};
  const crypto = cryptoApiWithBinding({buildKaigiAuthorizationProofV1: (...args) => {
    // A host without the check would return the commitment that a wrong secret opens.
    assert.deepEqual(args[8], stored);
    return kaigiAuthorizationResultV1(root);
  }});
  let stored = Buffer.alloc(32, 1);
  const proven = crypto.buildKaigiAuthorizationProofV1({...end, blinding: Buffer.alloc(32, 0x11), hostCommitment: stored});
  assert.deepEqual(proven.commitment, stored);
  stored = Buffer.alloc(32, 2);
  assert.throws(() => crypto.buildKaigiAuthorizationProofV1({
    ...end, blinding: Buffer.alloc(32, 0x11), hostCommitment: stored,
  }), /inconsistent/u);
  for (const [change, message] of [
    [{}, /hostCommitment/u],
    [{hostCommitment: Buffer.alloc(31)}, /hostCommitment/u],
    [{hostCommitment: Buffer.alloc(32, 0xff)}, /hostCommitment/u],
    [{action: "hostCreate", hostCommitment: Buffer.alloc(32, 1)}, /only a Kaigi hostEnd takes hostCommitment/u],
  ]) {
    const refused = {...end, blinding: Buffer.alloc(32, 0x11), ...change};
    assert.throws(() => crypto.buildKaigiAuthorizationProofV1(refused), message);
    assert.deepEqual(refused.blinding, Buffer.alloc(32));
  }
});

test("final Kaigi authorization rejects lossy or retired inputs and clears blinding before returning", () => {
  let called = false;
  const crypto = cryptoApiWithBinding({buildKaigiAuthorizationProofV1: () => { called = true; }});
  for (const change of [
    {participationSequence: 1}, {participationSequence: "1"}, {participationSequence: -1n},
    {participationSequence: 1n << 64n}, {action: "JOIN"}, {action: 1},
    {seed: Buffer.alloc(32)}, {roster_root_hex: "00".repeat(32)},
    {preRosterRoot: Buffer.alloc(31)}, {preRosterRoot: Buffer.alloc(32, 1)},
    {activeCommitment: Buffer.alloc(31)}, {activeCommitment: Buffer.alloc(32, 0xff)},
    {action: "join"}, {networkId: "untrusted-network"},
    {callId: {domainId: "x", callName: "y", alias: "z"}}, {subjectId: " subject "},
  ]) {
    const input = {...kaigiAuthorizationInputV1(), ...change};
    assert.throws(() => crypto.buildKaigiAuthorizationProofV1(input));
    assert.deepEqual(input.blinding, Buffer.alloc(32));
  }
  for (const blinding of [new Uint8Array(31).fill(1), new Uint8Array(33).fill(1)]) {
    assert.throws(() => crypto.buildKaigiAuthorizationProofV1({...kaigiAuthorizationInputV1(), blinding}));
    assert.ok(blinding.every((byte) => byte === 0));
  }
  const shared = new Uint8Array(new SharedArrayBuffer(32)).fill(1);
  // Own properties cannot disguise the actual backing store from the guard.
  Object.defineProperty(shared, "buffer", {value: new ArrayBuffer(32)});
  assert.throws(() => crypto.buildKaigiAuthorizationProofV1({...kaigiAuthorizationInputV1(), blinding: shared}), /private mutable/u);
  assert.ok(shared.every((byte) => byte === 0));
  assert.equal(called, false);
});

test("final Kaigi authorization clears blinding on native failure and rejects malformed public results", () => {
  const nativeFailure = cryptoApiWithBinding({buildKaigiAuthorizationProofV1: () => {throw new Error("native proof rejected");}});
  const input = kaigiAuthorizationInputV1();
  assert.throws(() => nativeFailure.buildKaigiAuthorizationProofV1(input), /native proof rejected/u);
  assert.deepEqual(input.blinding, Buffer.alloc(32));
  for (const mutation of [
    {commitment: Buffer.alloc(32, 0xff)}, {commitment: Buffer.alloc(32, 2)},
    {authorization: Buffer.alloc(31)},
    {nullifier: Buffer.alloc(32, 0xff)}, {proof: Buffer.alloc(0)}, {preRosterRoot: Buffer.alloc(32)},
  ]) {
    const input = kaigiAuthorizationInputV1();
    const crypto = cryptoApiWithBinding({buildKaigiAuthorizationProofV1: (...args) => ({...kaigiAuthorizationResultV1(args[7]), ...mutation})});
    assert.throws(() => crypto.buildKaigiAuthorizationProofV1(input));
    assert.deepEqual(input.blinding, Buffer.alloc(32));
  }
});

function kaigiUsageInputV1() {
  return {
    networkId: NetworkId.fromBytes(Buffer.alloc(32, 0x13)),
    callId: { domainId: "wonderland.sora", callName: "host-usage" },
    hostId: "canonical-original-host", preRosterRoot: Buffer.alloc(32, 0x35),
    segmentIndex: 0xffff_ffff, durationMs: 0xffff_ffff_ffff_ffffn, billedGas: 0xffff_ffff_ffff_ffffn,
    hostCommitment: Buffer.alloc(32, 0x11), blinding: Buffer.alloc(32, 0x11),
  };
}
function kaigiUsageResultV1(root, host) {
  return {hostCommitment: Buffer.from(host), usageCommitment: Buffer.alloc(32, 0x12),
    preRosterRoot: Buffer.from(root), proof: Buffer.from([1, 2, 3])};
}

test("final Kaigi usage preserves the full context and exact metrics and consumes the supplied view", () => {
  const input = kaigiUsageInputV1();
  const owner = Buffer.alloc(40, 0x11);
  input.blinding = owner.subarray(4, 36);
  let calls = 0;
  const crypto = cryptoApiWithBinding({buildKaigiUsageProofV1: (...args) => {
    calls += 1;
    assert.deepEqual(Buffer.from(args[0]), Buffer.from(input.networkId.toBytes()));
    assert.deepEqual(args.slice(1, 4), [input.callId.domainId, input.callId.callName, input.hostId]);
    assert.deepEqual(args[4], input.preRosterRoot);
    assert.deepEqual(args.slice(5, 8), [input.segmentIndex, input.durationMs, input.billedGas]);
    assert.deepEqual(args[8], input.hostCommitment);
    assert.strictEqual(args[9], input.blinding);
    return kaigiUsageResultV1(args[4], args[8]);
  }});
  const result = crypto.buildKaigiUsageProofV1(input);
  assert.equal(calls, 1);
  assert.deepEqual(input.blinding, Buffer.alloc(32));
  assert.deepEqual(owner.subarray(0, 4), Buffer.alloc(4, 0x11));
  assert.deepEqual(owner.subarray(36), Buffer.alloc(4, 0x11));
  assert.deepEqual(result.hostCommitment, input.hostCommitment);
  assert.ok(Object.isFrozen(result));
  assert.equal(typeof buildKaigiUsageProofV1, "function");
});

test("final Kaigi usage rejects lossy metrics and unknown fields and clears every supplied blinding", () => {
  let called = false;
  const crypto = cryptoApiWithBinding({buildKaigiUsageProofV1: () => { called = true; }});
  for (const change of [
    {segmentIndex: -1}, {segmentIndex: 0.5}, {segmentIndex: 0x1_0000_0000}, {segmentIndex: 1n},
    {segmentIndex: NaN}, {segmentIndex: Infinity}, {durationMs: 0n}, {durationMs: 1}, {durationMs: -1n},
    {durationMs: 1n << 64n}, {billedGas: 1}, {billedGas: "1"}, {billedGas: -1n}, {billedGas: 1n << 64n},
    {hostCommitment: Buffer.alloc(32, 0xff)}, {hostCommitment: Buffer.alloc(31)},
    {preRosterRoot: Buffer.alloc(31)}, {networkId: "untrusted-network"}, {hostId: " host "},
    {callId: {domainId: "x", callName: "y", alias: "z"}}, {seed: Buffer.alloc(32)}, {usageCommitment: Buffer.alloc(32)},
  ]) {
    const input = {...kaigiUsageInputV1(), ...change};
    assert.throws(() => crypto.buildKaigiUsageProofV1(input));
    assert.deepEqual(input.blinding, Buffer.alloc(32));
  }
  for (const blinding of [new Uint8Array(31).fill(1), new Uint8Array(33).fill(1), new Uint8Array(new SharedArrayBuffer(32)).fill(1)]) {
    assert.throws(() => crypto.buildKaigiUsageProofV1({...kaigiUsageInputV1(), blinding}));
    assert.ok(blinding.every((byte) => byte === 0));
  }
  assert.equal(called, false);
});

test("final Kaigi usage clears blinding on native failure and rejects changed host root or malformed outputs", () => {
  const input = kaigiUsageInputV1();
  assert.throws(() => cryptoApiWithBinding({buildKaigiUsageProofV1: () => { throw new Error("opening mismatch"); }}).buildKaigiUsageProofV1(input), /opening mismatch/u);
  assert.deepEqual(input.blinding, Buffer.alloc(32));
  for (const mutation of [{hostCommitment: Buffer.alloc(32)}, {usageCommitment: Buffer.alloc(32, 0xff)},
    {usageCommitment: Buffer.alloc(31)}, {preRosterRoot: Buffer.alloc(32)}, {proof: Buffer.alloc(0)}]) {
    const input = kaigiUsageInputV1();
    const crypto = cryptoApiWithBinding({buildKaigiUsageProofV1: (...args) => ({...kaigiUsageResultV1(args[4], args[8]), ...mutation})});
    assert.throws(() => crypto.buildKaigiUsageProofV1(input));
    assert.deepEqual(input.blinding, Buffer.alloc(32));
  }
});
