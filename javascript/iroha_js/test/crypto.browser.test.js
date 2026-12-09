import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import {
  buildKaigiAuthorizationProofV1,
  generateKaigiBlindingV1,
  generateKeyPair,
  normalizeCryptoAlgorithm,
  supportedCryptoAlgorithms,
} from "../src/crypto.browser.js";
import * as srcBrowserCrypto from "../src/crypto.browser.js";
import * as distBrowserCrypto from "../dist/crypto.browser.js";
import * as srcPublicBrowserCrypto from "../src/public/crypto.browser.js";
import * as distPublicBrowserCrypto from "../dist/public/crypto.browser.js";
import * as srcBrowserFacade from "../src/browser.js";
import * as distBrowserFacade from "../dist/browser.js";
import * as srcPrivacyCapabilities from "../src/privacyCapabilities.js";
import * as distPrivacyCapabilities from "../dist/privacyCapabilities.js";

const RETIRED_STATIC_CRYPTO_CAPABILITY_LIST =
  ["SUPPORTED", "CRYPTO", "ALGORITHMS"].join("_");

test("browser crypto samples a canonical nonzero Kaigi blinding", () => {
  const blinding = generateKaigiBlindingV1();
  assert.equal(blinding.length, 32);
  assert.ok(blinding.some((byte) => byte !== 0));
  assert.ok(blinding[31] < 0x41);
});

test("browser crypto bundle rejects native Kaigi authorization proof construction and omits retired ZK-ACE helpers", () => {
  const blinding = Buffer.alloc(32, 0x11);
  assert.throws(
    () => buildKaigiAuthorizationProofV1({ blinding }),
    /buildKaigiAuthorizationProofV1 is unavailable in browser-only crypto builds/,
  );
  assert.deepEqual(blinding, Buffer.alloc(32));
  const originalFill = Uint8Array.prototype.fill;
  try {
    Uint8Array.prototype.fill = () => { throw new Error("replaced fill must not run"); };
    for (const crypto of [srcBrowserCrypto, distBrowserCrypto, srcPublicBrowserCrypto, distPublicBrowserCrypto]) {
      for (const method of ["buildKaigiAuthorizationProofV1", "buildKaigiUsageProofV1"]) {
        const secret = Uint8Array.from(Array(32).fill(0x11));
        assert.throws(() => crypto[method]({blinding: secret}), /unavailable/u);
        assert.ok(secret.every((byte) => byte === 0));
      }
    }
  } finally {
    Uint8Array.prototype.fill = originalFill;
  }
  for (const [label, crypto] of [
    ["src", srcBrowserCrypto],
    ["dist", distBrowserCrypto],
  ]) {
    assert.equal(
      "buildZkAceTransferAuthorizationV1" in crypto,
      false,
      `${label} retired ZK-ACE builder must be absent`,
    );
  }
});

test("browser crypto advertises only algorithms it can execute locally", () => {
  assert.deepEqual(supportedCryptoAlgorithms(), ["ed25519", "ml-dsa", "ml-dsa-87"]);
  assert.equal(generateKeyPair().algorithm, "ml-dsa");
  for (const algorithm of supportedCryptoAlgorithms()) {
    assert.equal(generateKeyPair({ algorithm }).algorithm, algorithm);
  }
  assert.equal(normalizeCryptoAlgorithm("gost3410-2012-256-paramset-a"), "gost3410-2012-256-paramset-a");
  for (const [label, crypto] of [
    ["src", srcBrowserCrypto],
    ["dist", distBrowserCrypto],
  ]) {
    assert.equal(RETIRED_STATIC_CRYPTO_CAPABILITY_LIST in crypto, false, label);
    assert.equal("_createCryptoApi" in crypto, false, label);
    for (const algorithm of [
      null,
      "",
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
      "GOST3410-2012-256-PARAMSET-A",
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
    ]) {
      assert.throws(
        () => crypto.normalizeCryptoAlgorithm(algorithm),
        /unsupported crypto algorithm/,
        `${label} must reject ${algorithm}`,
      );
    }
  }
  assert.equal(generateKeyPair({ algorithm: "ed25519", seed: Buffer.alloc(32, 7) }).algorithm, "ed25519");
  assert.throws(
    () => generateKeyPair({ algorithm: "ed25519", seed: Buffer.alloc(16, 7) }),
    /seed must be exactly 32 bytes/,
  );
  for (const crypto of [srcBrowserCrypto, distBrowserCrypto]) {
    for (const seed of [null, "", 0, false]) {
      assert.throws(
        () => crypto.generateKeyPair({ algorithm: "ed25519", seed }),
        /seed must be a Buffer, string, or ArrayBuffer view|seed must be exactly 32 bytes/,
      );
    }
  }
  assert.throws(
    () => generateKeyPair({ algorithm: "secp256k1", seed: Buffer.alloc(32, 7) }),
    /generateKeyPair\(secp256k1\) is unavailable in browser-only crypto builds/,
  );
});

const mlDsaSeeds = [
  // SHA-256 of expanded (secret, public) keys returned by Rust KeyPair::try_from_seed([0x51; 32], suite).
  ["ml-dsa", "65", "43faccd399bad5427da9e4cfdfd6de46ada8656f3042de5f6cab22f9933f2140",
    "7061ad8244578561927b9411af3988af4c87a3d4344a9fb5189f0471bd5bc343"],
  ["ml-dsa-87", "87", "5a40114a71519ab3ed9ff4dcf366756e5ac579f8bf9f6a1cecffa92701c65669",
    "febe2795f31bf5c04ad5bcebe781f2bc7a798e4ad616c65160db0a54492ae518"],
];

for (const [algorithm, parameterSet, secretDigest, publicDigest] of mlDsaSeeds) {
  test(`browser ${algorithm} keys and signatures match Rust and FIPS 204`, () => {
    const kat = readFileSync(new URL(
      `../../../crates/soranet_pq/tests/fixtures/nistkat/ml-dsa-${parameterSet}.rsp`, import.meta.url,
    ), "utf8");
    const fields = Object.fromEntries(kat.trim().split(/\r?\n/).map((line) => line.split(" = ")));
    const message = Buffer.from(fields.msg, "hex");
    const publicKey = Buffer.from(fields.pk, "hex");
    const privateKey = Buffer.from(fields.sk, "hex");
    const signed = Buffer.from(fields.sm, "hex");
    const signature = signed.subarray(0, signed.length - message.length);
    const options = algorithm === "ml-dsa" ? {} : { algorithm };
    for (const crypto of [srcPublicBrowserCrypto, distPublicBrowserCrypto]) {
      const seed = Buffer.alloc(32, 0x51);
      const pair = crypto.generateKeyPair({ ...options, seed });
      assert.equal(pair.algorithm, algorithm);
      assert.deepEqual(seed, Buffer.alloc(32, 0x51));
      assert.equal(createHash("sha256").update(pair.privateKey).digest("hex"), secretDigest);
      assert.equal(createHash("sha256").update(pair.publicKey).digest("hex"), publicDigest);
      assert.deepEqual(crypto.publicKeyFromPrivate(privateKey, options), publicKey);
      assert.deepEqual(crypto.loadKeyPair(privateKey, options), { algorithm, publicKey, privateKey, distid: null });
      assert.ok(crypto.verify(message, signature, publicKey, options));
      assert.ok(crypto.verify(message, crypto.sign(message, privateKey, options), publicKey, options));
      assert.equal(crypto.verify(Buffer.from("changed message"), signature, publicKey, options), false);
      assert.equal(crypto.verify(message, signature, pair.publicKey, options), false);
      assert.equal(crypto.verify(message, signature.subarray(1), publicKey, options), false);
      assert.equal(crypto.verify(message, signature, Buffer.alloc(publicKey.length), options), false);
      assert.throws(() => crypto.generateKeyPair({ ...options, seed: Buffer.alloc(32) }), /all zero/);
      for (const offset of [64, privateKey.length - 1]) {
        const damaged = Buffer.from(privateKey);
        damaged[offset] ^= 1;
        assert.throws(() => crypto.publicKeyFromPrivate(damaged, options), /inconsistent/);
        assert.throws(() => crypto.sign(message, damaged, options), /inconsistent/);
      }
      const malformed = Buffer.from(privateKey);
      malformed[128] = 0xff;
      assert.throws(() => crypto.loadKeyPair(malformed, options), /coefficient/);
    }
  });
}

test("browser crypto exposes recovery phrase helpers in source and dist bundles", () => {
  const entropy = Buffer.from(Array.from({ length: 32 }, (_, index) => index + 1));

  for (const [label, crypto] of [
    ["src", srcBrowserCrypto],
    ["dist", distBrowserCrypto],
  ]) {
    const recovery = crypto.ed25519SeedToRecoveryPhrase(entropy);

    assert.equal(recovery.wordCount, 24, `${label} exports 24-word Ed25519 seed recovery`);
    assert.equal(recovery.words.length, 24, `${label} recovery word count matches`);
    assert.equal(crypto.validateRecoveryPhrase(recovery.phrase), true, `${label} validates generated phrase`);
    assert.deepEqual(crypto.recoveryPhraseToEntropy(recovery.phrase), entropy, `${label} recovers original seed`);
    assert.deepEqual(
      crypto.deriveEd25519SeedFromRecoveryPhrase(recovery.phrase),
      entropy,
      `${label} derives original Ed25519 seed`,
    );
    const shortEntropy = Buffer.alloc(16, 7);
    const shortRecovery = crypto.entropyToRecoveryPhrase(shortEntropy);
    assert.equal(
      crypto
        .deriveEd25519SeedFromRecoveryPhrase(shortRecovery.phrase)
        .toString("hex"),
      "d761d406af2a4a5a15f67c924378ed88d1f85c13f1a37fc7366f59789b3bcd65",
      `${label} expands 12-word entropy deterministically`,
    );
    assert.throws(
      () => crypto.normalizeRecoveryPhrase(recovery.words.slice(0, 11).join(" ")),
      /12 or 24 words/,
      `${label} rejects unsupported word count`,
    );
    assert.throws(
      () => crypto.entropyToRecoveryPhrase(Buffer.alloc(20)),
      /16 or 32 bytes/,
      `${label} rejects unsupported entropy length`,
    );
  }
});

test("mapped browser crypto keeps the native-only local catalog fail closed", () => {
  for (const [label, crypto] of [["src", srcBrowserCrypto], ["dist", distBrowserCrypto]]) {
    assert.equal(crypto.isPrivacyNativeAvailable(), false, `${label} privacy bridge must be unavailable`);
    assert.throws(
      () => crypto.privacyCompiledProfileCatalogV1(),
      /unavailable in browser-only crypto builds/,
    );
    for (const retired of [
      "privacyCapabilitiesV1",
      "privacyProofRequestV1",
      "privacyBuildProofV1",
      "privacyVerifyProofV1",
    ]) {
      assert.equal(retired in crypto, false, `${label} ${retired} must be retired`);
    }
  }
});

test("browser graphs expose no legacy JSON privacy capability surface", () => {
  for (const [label, browser] of [
    ["src", srcBrowserFacade],
    ["dist", distBrowserFacade],
  ]) {
    assert.equal(
      "privacyCompiledProfileCatalogV1" in browser,
      false,
      `${label} broad browser facade must omit native build metadata`,
    );
    assert.equal("privacyCapabilitiesV1" in browser, false);
  }
  for (const [label, capabilities] of [
    ["src", srcPrivacyCapabilities],
    ["dist", distPrivacyCapabilities],
  ]) {
    assert.equal(
      typeof capabilities.getPrivacyExact12CapabilityManifestV1,
      "function",
      `${label} keeps the fail-closed native Exact12 entry point`,
    );
    assert.equal(
      Object.hasOwn(capabilities, "getPrivacyCapabilitiesV1"),
      false,
      `${label} removes the legacy JSON fetch`,
    );
    assert.equal(
      Object.hasOwn(capabilities, "parsePrivacyCapabilitySnapshotV1"),
      false,
      `${label} removes the legacy JSON parser`,
    );
  }
});

test("browser crypto covers the package root crypto export surface", () => {
  const indexSource = readFileSync(new URL("../src/index.js", import.meta.url), "utf8");
  const browserCryptoSource = readFileSync(
    new URL("../src/crypto.browser.js", import.meta.url),
    "utf8",
  );
  const exportBlocks = [
    ...indexSource.matchAll(/export\s+\{([\s\S]*?)\}\s+from\s+"([^"]+)";/g),
  ];
  const cryptoExportBlock = exportBlocks.find((match) => match[2] === "./crypto.js");
  assert.ok(cryptoExportBlock);
  const rootCryptoExports = cryptoExportBlock[1]
    .split(",")
    .map((name) => name.trim())
    .filter(Boolean);
  const browserExports = new Set(
    [...browserCryptoSource.matchAll(/export\s+(?:const|function|class)\s+([A-Za-z0-9_]+)/g)]
      .map((match) => match[1]),
  );
  for (const match of browserCryptoSource.matchAll(/export\s+\{([\s\S]*?)\}\s*;/g)) {
    for (const specifier of match[1].split(",")) {
      const name = specifier.trim().split(/\s+as\s+/u).at(-1);
      if (name) browserExports.add(name);
    }
  }
  assert.deepEqual(
    rootCryptoExports.filter((name) => !browserExports.has(name)),
    [],
  );
});

test("browser package wiring omits the retired privacy catalog module", () => {
  const packageJson = JSON.parse(
    readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  );
  assert.equal(packageJson.exports["./crypto"].browser, "./dist/public/crypto.browser.js");
  assert.equal(packageJson.browser["./dist/crypto.js"], "./dist/cryptoInternal.browser.js");

  for (const [label, relativePath] of [
    ["src", "../src/privacyAlgorithms.js"],
    ["dist", "../dist/privacyAlgorithms.js"],
  ]) {
    assert.equal(
      existsSync(new URL(relativePath, import.meta.url)),
      false,
      `${label} privacy catalog must remain deleted`,
    );
  }
});
