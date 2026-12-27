import { universalArtifactInput } from "./contractArtifactTestHelpers.js";
import assert from "node:assert/strict";
import test from "node:test";

import { AccountIdBytes } from "../src/accountIdCommitment.js";
import { normalizeAuthorityWitnessJson } from "../src/authorityWitness.js";
import {
  buildProposeDeployContractInstruction,
  buildRegisterSmartContractBytesInstruction,
} from "../src/instructionBuilders.js";
import { parseMultisigMemberPublicKey } from "../src/multisig.js";
import { normalizeMultisigSpecPayload } from "../src/multisigSpecResponse.js";
import { canonicalBase64DecodedLength } from "../src/proofAttachment.js";
import { isStandardBase64Text } from "../src/strictLosslessJson.js";
import { ToriiClient, hashIdentifierEncryptedInput } from "../src/toriiClient.js";
import { strictDecodeBase64 } from "../src/toriiClientEncoding.js";
import { ValidationErrorCode } from "../src/validationError.js";

test("builders reject invalid base64 payloads", () => {
  const codeHash = Buffer.alloc(32, 0xaa);
  const validCode = Buffer.from("iroha-code-bytes").toString("base64");
  const invalidCode = `${validCode.slice(0, 4)}*${validCode.slice(4)}`;
  assert.throws(
    () =>
      buildRegisterSmartContractBytesInstruction(universalArtifactInput({
        codeHash,
        code: invalidCode,
      })),
    (error) => {
      assert.equal(error?.code, ValidationErrorCode.INVALID_STRING);
      assert.match(String(error?.message), /base64/i);
      return true;
    },
  );
});

test("the base64 text check accepts exactly the anchored alphabet and padding pattern", () => {
  const pattern = /^[A-Za-z0-9+/]*={0,2}$/u;
  const symbols = ["A", "z", "9", "+", "/", "=", "-", " ", "\n", "\u00a0", "\uff83", "\ud83d"];
  let texts = [""];
  for (let length = 0; length <= 4; length += 1) {
    for (const text of texts) assert.equal(isStandardBase64Text(text), pattern.test(text), JSON.stringify(text));
    texts = texts.flatMap((text) => symbols.map((symbol) => text + symbol));
  }
});

test("a full proof read beside an I105 account address is valid base64", () => {
  // The kana of an account address makes the engine store the response, and every string cut
  // from it, as two-byte text. Node 22 refused such a proof from 6,291,432 bytes.
  const proof = Buffer.alloc(8 * 1024 * 1024, 255);
  const base64 = proof.toString("base64");
  const beside = `\uff83${base64}`.slice(1);
  assert.equal(beside === base64, true);
  assert.equal(canonicalBase64DecodedLength(beside), proof.length);
  assert.equal(Buffer.compare(strictDecodeBase64(beside), proof), 0);
  assert.throws(() => canonicalBase64DecodedLength(`${beside.slice(0, -1)}-`), TypeError);
});

test("long hexadecimal text is judged by its content, not by the size of the pattern stack", () => {
  // Text cut from two-byte text, as the strict JSON reader does. With the u flag Node 22 kept
  // backtracking state per character and threw RangeError from 8,388,576 characters.
  const cut = (text) => `\uff83${text}`.slice(1);
  const hex = "5a".repeat(8 * 1024 * 1024 + 1);
  const long = cut(hex);
  assert.equal(hashIdentifierEncryptedInput(long), hashIdentifierEncryptedInput(hex));

  const refusals = [
    [() => normalizeAuthorityWitnessJson({ kind: "Single", payload: long }), TypeError],
    [() => parseMultisigMemberPublicKey(long), Error],
    [() => AccountIdBytes.fromCanonicalHex(cut(`0x${hex}`)), Error],
    [() => ToriiClient._normalizePrivateKey(long), /32- or 64-byte ed25519 private key/u],
    [() => buildProposeDeployContractInstruction({
      contractAddress: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw",
      codeHash: "aa".repeat(32),
      abiHash: "bb".repeat(32),
      manifestProvenance: {
        signer: "ed0120EDF6D7B52C7032D03AEC696F2068BD53101528F3C7B6081BFF05A1662D7FC245",
        signature: long,
      },
    }), /manifestProvenance\.signature must contain at most 4627 bytes/u],
  ];
  for (const [call, expected] of refusals) {
    assert.throws(call, (error) => {
      assert.doesNotMatch(error.message, /call stack/u);
      if (expected instanceof RegExp) assert.match(error.message, expected);
      else assert(error instanceof expected);
      return true;
    });
  }
});

test("a multisig member key is lowercase header digits followed by uppercase key digits", () => {
  const spec = (publicKey) => ({
    policy: { version: 1, threshold: 1, members: [{ public_key: publicKey, weight: 1 }] },
    transaction_ttl_ms: 1,
  });
  const pattern = /^[0-9a-f]+[0-9A-F]*$/u;
  const symbols = ["0", "9", "a", "f", "A", "F", "g", "\uff21"];
  let texts = [""];
  for (let length = 0; length <= 5; length += 1) {
    for (const text of texts) {
      let accepted = true;
      try {
        normalizeMultisigSpecPayload(spec(text));
      } catch {
        accepted = false;
      }
      assert.equal(accepted, pattern.test(text), JSON.stringify(text));
    }
    texts = texts.flatMap((text) => symbols.map((symbol) => text + symbol));
  }
});

test("a long malformed multisig member key is refused in linear time", () => {
  // A node chooses this text. The earlier pattern rescanned the digits from every position: 80,000
  // characters took 5 s of processor time, so 160,000 take about 20 s, and a linear check takes a
  // few milliseconds. The limit is processor time because wall time on a busy host says little.
  const spec = {
    policy: { version: 1, threshold: 1, members: [{ public_key: `${"1".repeat(160_000)}x`, weight: 1 }] },
    transaction_ttl_ms: 1,
  };
  const started = process.cpuUsage();
  assert.throws(() => normalizeMultisigSpecPayload(spec), /public_key must be a public key multihash/u);
  const { user, system } = process.cpuUsage(started);
  assert.ok(user + system < 1_000_000, `the check took ${(user + system) / 1_000_000} s of processor time`);
});
