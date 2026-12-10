// Checks the account ID commitment against the normative vectors of
// specs/account_id_commitment.md section 10 (fixtures/account/id_commitment_vectors.json).

import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { fileURLToPath } from "node:url";

import { blake2b } from "@noble/hashes/blake2.js";

import {
  ACCOUNT_ID_DIGEST_LENGTH,
  ACCOUNT_ID_LENGTH,
  AccountIdBytes,
  AccountIdClass,
  AccountIdCommitmentError,
  AccountIdCommitmentInputError,
  AccountIdCommitmentInputReason,
  MAX_I105_PAYLOAD_SYMBOLS,
  accountCurveIdOf,
  accountIdDigest,
  accountIdPersonalization,
  algorithmOfAccountCurveId,
  canonicalMultisigMembers,
  multisigIdPreimage,
  protocolIdPreimage,
  singleKeyIdPreimage,
} from "../src/accountIdCommitment.js";

const FIXTURE = JSON.parse(
  fs.readFileSync(
    fileURLToPath(new URL("../../../fixtures/account/id_commitment_vectors.json", import.meta.url)),
    "utf8",
  ),
);
const DISCRIMINANTS = FIXTURE.layout.chain_discriminants;
const CLASS_BY_NAME = new Map(Object.values(AccountIdClass).map((value) => [value.name, value]));

function hex(text) {
  assert.match(text, /^(?:[0-9a-f]{2})*$/u);
  return Uint8Array.from(text.match(/../gu) ?? [], (pair) => Number.parseInt(pair, 16));
}

function toHex(bytes) {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

function positive(caseId) {
  const vector = FIXTURE.positive.find((entry) => entry.case_id === caseId);
  assert.ok(vector, caseId);
  return vector;
}

function membersOf(controller) {
  return controller.members.map((member) => ({
    algorithm: member.algorithm,
    publicKey: hex(member.public_key_hex),
    weight: member.weight,
  }));
}

function preimageOf(vector) {
  if (vector.protocol) {
    return protocolIdPreimage(hex(vector.protocol.domain_hex), vector.protocol.fields_hex.map(hex));
  }
  const { controller } = vector;
  if (controller.kind === "single") {
    return singleKeyIdPreimage(controller.algorithm, hex(controller.public_key_hex));
  }
  return multisigIdPreimage({
    version: controller.version,
    threshold: controller.threshold,
    members: membersOf(controller),
  });
}

function idOf(vector) {
  if (vector.protocol) {
    return AccountIdBytes.protocol(hex(vector.protocol.domain_hex), vector.protocol.fields_hex.map(hex));
  }
  const { controller } = vector;
  if (controller.kind === "single") {
    return AccountIdBytes.singleKey(controller.algorithm, hex(controller.public_key_hex));
  }
  return AccountIdBytes.multisig({
    version: controller.version,
    threshold: controller.threshold,
    members: membersOf(controller),
  });
}

function negative(caseId) {
  const vector = FIXTURE.negative.find((entry) => entry.case_id === caseId);
  assert.ok(vector, caseId);
  return vector;
}

// The ID a witness commits to; throws the input error of a malformed witness.
function witnessId(witness) {
  if (witness.kind === "single") {
    if (witness.key_from) {
      const { controller } = positive(witness.key_from);
      return AccountIdBytes.singleKey(controller.algorithm, hex(controller.public_key_hex));
    }
    return AccountIdBytes.singleKey(witness.algorithm, hex(witness.public_key_hex));
  }
  assert.equal(witness.kind, "multisig");
  const { controller } = positive(witness.members_from);
  let members = membersOf(controller);
  if (witness.member_order) {
    members = witness.member_order.map((name) => members.find((member) => member.algorithm === name));
  }
  return AccountIdBytes.multisig({ version: controller.version, threshold: controller.threshold, members });
}

function witnessClass(witness) {
  return witness.kind === "single" ? AccountIdClass.SINGLE_KEY : AccountIdClass.MULTISIG;
}

function authorityId(name) {
  const source = FIXTURE.positive.find((entry) => entry.case_id === name)?.id_hex ?? negative(name).input_hex;
  return AccountIdBytes.parse(hex(source));
}

function codeOf(body) {
  try {
    body();
  } catch (error) {
    assert.ok(error instanceof AccountIdCommitmentError, String(error));
    return error.code;
  }
  return undefined;
}

test("commitment parameters and check values match the fixture", () => {
  const { commitment, layout } = FIXTURE;
  assert.equal(commitment.function, "blake2b");
  assert.equal(commitment.digest_len, ACCOUNT_ID_DIGEST_LENGTH);
  assert.equal(commitment.key_len, 0);
  assert.equal(commitment.personalization_ascii, "iroha:acct:id:v1");
  assert.deepEqual(accountIdPersonalization(), hex(commitment.personalization_hex));
  assert.deepEqual(hex(commitment.salt_hex), new Uint8Array(16));
  for (const check of commitment.check_values) {
    const input = hex(check.input_hex);
    if (check.digest_len === ACCOUNT_ID_DIGEST_LENGTH) {
      assert.equal(toHex(accountIdDigest(input)), check.digest_hex);
    } else {
      assert.equal(check.digest_len, 32);
      const digest = blake2b(input, { dkLen: 32, personalization: accountIdPersonalization() });
      assert.equal(toHex(digest), check.digest_hex);
      assert.notEqual(toHex(accountIdDigest(input).subarray(0, 32)), check.digest_hex);
    }
  }
  assert.equal(layout.id_len, ACCOUNT_ID_LENGTH);
  assert.equal(layout.headers.single, AccountIdClass.SINGLE_KEY.header);
  assert.equal(layout.headers.multisig, AccountIdClass.MULTISIG.header);
  assert.equal(layout.headers.protocol, AccountIdClass.PROTOCOL.header);
});

test("curve identifiers follow the section 3.2 table, never the wire tag", () => {
  assert.equal(FIXTURE.algorithms.length, 13);
  for (const entry of FIXTURE.algorithms) {
    assert.equal(accountCurveIdOf(entry.algorithm), entry.curve_id, entry.algorithm);
    assert.equal(algorithmOfAccountCurveId(entry.curve_id), entry.algorithm);
    assert.notEqual(entry.public_key_wire_tag, entry.curve_id, entry.algorithm);
  }
  assert.equal(algorithmOfAccountCurveId(0), undefined);
  assert.equal(algorithmOfAccountCurveId(6), undefined);
  assert.equal(accountCurveIdOf("Ed25519"), undefined);
});

test("every positive vector reproduces its preimage, ID and literals", () => {
  assert.equal(FIXTURE.positive.length, 10);
  for (const vector of FIXTURE.positive) {
    const caseId = vector.case_id;
    const preimage = preimageOf(vector);
    assert.equal(toHex(preimage), vector.preimage_hex, caseId);
    assert.equal(preimage.length, vector.preimage_len, caseId);
    assert.equal(toHex(blake2b(preimage, { dkLen: 32 })), vector.preimage_blake2b256_hex, caseId);

    const id = idOf(vector);
    assert.equal(toHex(id.bytes), vector.id_hex, caseId);
    assert.equal(toHex(accountIdDigest(preimage)), vector.id_hex.slice(4), caseId);
    assert.equal(toHex(id.digest), vector.id_hex.slice(4), caseId);
    assert.equal(id.canonicalHex, vector.canonical_hex, caseId);
    assert.ok(AccountIdBytes.parse(hex(vector.id_hex)).equals(id), caseId);
    assert.ok(AccountIdBytes.fromCanonicalHex(vector.canonical_hex).equals(id), caseId);
    assert.equal(id.accountClass, CLASS_BY_NAME.get(vector.class), caseId);
    if (id.accountClass === AccountIdClass.SINGLE_KEY) {
      assert.equal(id.curveId, vector.controller.curve_id, caseId);
      assert.equal(id.singleKeyAlgorithm, vector.controller.algorithm, caseId);
    } else {
      assert.equal(id.curveId, undefined, caseId);
      assert.equal(id.singleKeyAlgorithm, undefined, caseId);
    }

    assert.deepEqual(Object.keys(vector.i105).sort(), ["sora", "test"]);
    for (const [sentinel, literal] of Object.entries(vector.i105)) {
      const discriminant = DISCRIMINANTS[sentinel];
      assert.equal(id.toI105(discriminant), literal, `${caseId} ${sentinel}`);
      assert.ok(AccountIdBytes.fromI105ForDiscriminant(literal, discriminant).equals(id), `${caseId} ${sentinel}`);
      const decoded = AccountIdBytes.fromI105(literal);
      assert.equal(decoded.discriminant, discriminant, `${caseId} ${sentinel}`);
      assert.ok(decoded.id.equals(id), `${caseId} ${sentinel}`);
      assert.equal([...literal].length, vector.i105_chars, caseId);
      assert.equal(Buffer.byteLength(literal, "utf8"), vector.i105_utf8_bytes, caseId);
    }
  }
});

test("multisig members are hashed only in canonical order", () => {
  const { controller } = positive("V8");
  const canonical = membersOf(controller);
  assert.deepEqual(canonicalMultisigMembers([...canonical].reverse()), canonical);

  const forbidden = FIXTURE.negative.find((entry) => entry.case_id === "N15");
  const wireTagOrder = forbidden.witness.member_order.map((name) =>
    canonical.find((member) => member.algorithm === name));
  assert.equal(wireTagOrder.filter(Boolean).length, canonical.length);
  const reasonOf = (body) => {
    try {
      body();
    } catch (error) {
      assert.ok(error instanceof AccountIdCommitmentInputError, String(error));
      return error.reason;
    }
    return undefined;
  };
  const threshold = controller.threshold;
  assert.equal(
    reasonOf(() => AccountIdBytes.multisig({ version: 1, threshold, members: wireTagOrder })),
    AccountIdCommitmentInputReason.NON_CANONICAL_MEMBER_ORDER,
  );
  assert.equal(
    reasonOf(() => multisigIdPreimage({ version: 1, threshold, members: [...canonical, canonical[3]] })),
    AccountIdCommitmentInputReason.NON_CANONICAL_MEMBER_ORDER,
  );
  assert.equal(
    reasonOf(() => AccountIdBytes.multisig({ version: 2, threshold, members: canonical })),
    AccountIdCommitmentInputReason.UNSUPPORTED_POLICY_VERSION,
  );
  assert.equal(
    reasonOf(() => AccountIdBytes.multisig({ version: 1, threshold: 0, members: canonical })),
    AccountIdCommitmentInputReason.ZERO_THRESHOLD,
  );
  assert.equal(
    reasonOf(() => AccountIdBytes.multisig({ version: 1, threshold: 6, members: canonical })),
    AccountIdCommitmentInputReason.THRESHOLD_ABOVE_TOTAL_WEIGHT,
  );
  assert.equal(
    reasonOf(() => AccountIdBytes.multisig({ version: 1, threshold, members: [] })),
    AccountIdCommitmentInputReason.MEMBER_COUNT,
  );
  assert.equal(
    reasonOf(() => AccountIdBytes.multisig({
      version: 1,
      threshold: 1,
      members: [{ ...canonical[0], weight: 0 }],
    })),
    AccountIdCommitmentInputReason.ZERO_WEIGHT,
  );
  assert.equal(
    reasonOf(() => AccountIdBytes.singleKey("ed448", new Uint8Array(57))),
    AccountIdCommitmentInputReason.UNKNOWN_ALGORITHM,
  );
  assert.equal(
    AccountIdBytes.parse(hex(forbidden.forbidden_id_hex)).equals(
      AccountIdBytes.multisig({ version: 1, threshold, members: canonical }),
    ),
    false,
  );
});

test("every negative vector of the parser, text and hex layers fails with its code", () => {
  assert.equal(FIXTURE.negative.length, 22);
  const checked = new Set();
  for (const vector of FIXTURE.negative) {
    const caseId = vector.case_id;
    switch (vector.layer) {
      case "id_bytes": {
        const input = hex(vector.input_hex);
        if (vector.outcome === "parses") {
          const parsed = AccountIdBytes.parse(input);
          assert.equal(parsed.accountClass, CLASS_BY_NAME.get(vector.parsed.class), caseId);
          assert.equal(parsed.curveId, vector.parsed.curve_id, caseId);
        } else {
          assert.equal(vector.outcome, "error", caseId);
          assert.equal(codeOf(() => AccountIdBytes.parse(input)), vector.expected_error, caseId);
        }
        checked.add(caseId);
        break;
      }
      case "i105":
        assert.equal(
          codeOf(() => AccountIdBytes.fromI105ForDiscriminant(vector.input, vector.chain_discriminant)),
          vector.expected_error,
          caseId,
        );
        checked.add(caseId);
        break;
      case "hex":
        assert.equal(codeOf(() => AccountIdBytes.fromCanonicalHex(vector.input)), vector.expected_error, caseId);
        checked.add(caseId);
        break;
      case "admission":
        break;
      default:
        assert.fail(`unknown layer in ${caseId}`);
    }
  }
  assert.deepEqual(
    [...checked].sort(),
    ["N1", "N2a", "N2b", "N3", "N4", "N5", "N6", "N7", "N8", "N9", "N10", "N11", "N12", "N13", "N14", "N21"].sort(),
  );
});

test("the parser and hex decoder follow the section 2.3 order", () => {
  const digest = hex(FIXTURE.positive[0].id_hex).subarray(2);
  const parseCode = (bytes) => codeOf(() => AccountIdBytes.parse(Uint8Array.from(bytes)));
  assert.equal(parseCode([]), "ERR_INVALID_LENGTH");
  assert.equal(parseCode([0x3f]), "ERR_UNEXPECTED_EXTENSION_FLAG");
  assert.equal(parseCode([0x3e]), "ERR_UNKNOWN_ADDRESS_CLASS");
  assert.equal(parseCode([0x22]), "ERR_INVALID_HEADER_VERSION");
  assert.equal(parseCode([0x02]), "ERR_INVALID_NORM_VERSION");
  assert.equal(parseCode([0x04]), "ERR_INVALID_LENGTH");
  assert.equal(parseCode([0x14, 0x01, ...digest]), "ERR_INVALID_CURVE_BYTE");
  assert.equal(parseCode([0x04, 0xff, ...digest]), undefined);

  const hexCode = (text) => codeOf(() => AccountIdBytes.fromCanonicalHex(text));
  assert.equal(hexCode("0401"), "ERR_INVALID_HEX_ADDRESS");
  assert.equal(hexCode("0x040"), "ERR_INVALID_HEX_ADDRESS");
  assert.equal(hexCode("0X04"), "ERR_INVALID_HEX_ADDRESS");
  assert.equal(hexCode("0x"), "ERR_INVALID_LENGTH");
  assert.equal(hexCode("0x0201"), "ERR_INVALID_NORM_VERSION");
  assert.equal(hexCode("0x0401"), "ERR_INVALID_LENGTH");
});

test("admission vectors refuse their witness binding", () => {
  // Section 5.3 steps without a transaction, as the Rust vector test checks them: W1 (the
  // authority's class), W2 (the witness class), W3 (the witness commitment) and W4 (the binding).
  // W2b (N18, N19) is the node's multisig bundle check on a signed transaction; here only its
  // precondition is checked, that the witness itself binds to the authority.
  const steps = {};
  for (const vector of FIXTURE.negative) {
    const admission = vector.layer === "admission" ? vector : vector.admission;
    if (!admission) {
      continue;
    }
    const caseId = vector.case_id;
    const authority = authorityId(admission.authority);
    const { witness } = admission;
    steps[caseId] = admission.expected_step;
    switch (admission.expected_step) {
      case "W1":
        assert.equal(authority.accountClass, AccountIdClass.PROTOCOL, caseId);
        break;
      case "W2":
        assert.notEqual(witnessClass(witness), authority.accountClass, caseId);
        break;
      case "W3":
        assert.throws(
          () => witnessId(witness),
          (error) => error instanceof AccountIdCommitmentInputError
            && error.reason === AccountIdCommitmentInputReason.NON_CANONICAL_MEMBER_ORDER,
          caseId,
        );
        assert.ok(FIXTURE.positive.every((entry) => entry.id_hex !== admission.forbidden_id_hex), caseId);
        break;
      case "W4":
        assert.equal(witnessClass(witness), authority.accountClass, caseId);
        assert.equal(witnessId(witness).equals(authority), false, caseId);
        break;
      case "W2b":
        assert.ok(witnessId(witness).equals(authority), caseId);
        break;
      default:
        assert.fail(`unknown step in ${caseId}`);
    }
  }
  assert.deepEqual(steps, {
    N13: "W4", N14: "W4", N15: "W3", N16: "W1", N17: "W2", N18: "W2b", N19: "W2b", N20: "W4",
  });
});

test("sentinels round-trip and another chain is refused after decoding", () => {
  const id = AccountIdBytes.parse(hex(positive("V1").id_hex));
  const protocol = AccountIdBytes.parse(hex(positive("V7").id_hex));
  const sora = id.toI105(DISCRIMINANTS.sora);
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(sora, DISCRIMINANTS.test)), "ERR_UNEXPECTED_NETWORK_PREFIX");
  assert.ok(id.toI105(0).startsWith("devQ"));
  const dev = AccountIdBytes.fromI105(id.toI105(0));
  assert.equal(dev.discriminant, 0);
  assert.ok(dev.id.equals(id));
  for (const discriminant of [42, 421, 7, 65_535]) {
    for (const account of [id, protocol]) {
      const literal = account.toI105(discriminant);
      assert.ok(literal.startsWith(`n${discriminant}`), literal);
      const decoded = AccountIdBytes.fromI105(literal);
      assert.equal(decoded.discriminant, discriminant, literal);
      assert.ok(decoded.id.equals(account), literal);
      assert.ok(AccountIdBytes.fromI105ForDiscriminant(literal, discriminant).equals(account), literal);
    }
    // A protocol ID's first base-105 digit is 1, spelled "2": its payload starts with a digit,
    // which a greedy reading of the sentinel would take as one more sentinel digit.
    assert.equal(protocol.toI105(discriminant)[`n${discriminant}`.length], "2");
  }
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(id.toI105(421), 42)), "ERR_UNEXPECTED_NETWORK_PREFIX");
  const { test: testLiteral } = positive("V1").i105;
  const corrupted = testLiteral.slice(0, -1) + (testLiteral.endsWith("2") ? "3" : "2");
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(corrupted, DISCRIMINANTS.sora)), "ERR_CHECKSUM_MISMATCH");
});

test("text errors follow section 2.4", () => {
  const { sora } = positive("V1").i105;
  const code = (literal) => codeOf(() => AccountIdBytes.fromI105(literal));
  assert.equal(code(sora.slice(4)), "ERR_MISSING_I105_SENTINEL");
  assert.equal(code(`x${sora}`), "ERR_MISSING_I105_SENTINEL");
  assert.equal(code("sora"), "ERR_I105_TOO_SHORT");
  assert.equal(code("soraQ"), "ERR_I105_TOO_SHORT");
  // A numeric spelling with a leading zero is no sentinel.
  assert.equal(code(sora.replace("sora", "n0753")), "ERR_MISSING_I105_SENTINEL");
  assert.equal(code(`${sora.slice(0, -1)}0`), "ERR_INVALID_I105_CHAR");
  assert.throws(() => AccountIdBytes.fromI105(`${sora.slice(0, -1)}0`), /"0"/u);
  assert.equal(code(`sora${"2".repeat(MAX_I105_PAYLOAD_SYMBOLS + 1)}`), "ERR_DECODE_RESOURCE_LIMIT");
  // The bound is checked before the alphabet.
  assert.equal(code(`sora${"0".repeat(MAX_I105_PAYLOAD_SYMBOLS + 1)}`), "ERR_DECODE_RESOURCE_LIMIT");
});

test("the resource bound is inclusive and counted in symbols", () => {
  assert.equal(MAX_I105_PAYLOAD_SYMBOLS, 16_384);
  const code = (literal) => codeOf(() => AccountIdBytes.fromI105(literal));
  assert.equal(code(`sora${"2".repeat(MAX_I105_PAYLOAD_SYMBOLS)}`), "ERR_CHECKSUM_MISMATCH");
  assert.equal(code(`sora${"2".repeat(MAX_I105_PAYLOAD_SYMBOLS + 1)}`), "ERR_DECODE_RESOURCE_LIMIT");
  // Symbols, not UTF-8 bytes or UTF-16 units: 6,000 kana are 18,000 bytes.
  assert.equal(code(`sora${"ｲ".repeat(6_000)}`), "ERR_CHECKSUM_MISMATCH");
  assert.equal(code(`sora${"ｲ".repeat(MAX_I105_PAYLOAD_SYMBOLS + 1)}`), "ERR_DECODE_RESOURCE_LIMIT");
  // A symbol outside the basic multilingual plane is one symbol, and not an I105 symbol.
  assert.equal(code(`sora${"2".repeat(MAX_I105_PAYLOAD_SYMBOLS - 1)}😀`), "ERR_INVALID_I105_CHAR");
});

test("numeric sentinels meet the resource bound before any conversion", () => {
  // In "n42..." the reading n4 has the longest payload, one symbol more than n42.
  const over = `n42${"2".repeat(MAX_I105_PAYLOAD_SYMBOLS)}`;
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(over, 42)), "ERR_DECODE_RESOURCE_LIMIT");
  assert.equal(codeOf(() => AccountIdBytes.fromI105(over)), "ERR_DECODE_RESOURCE_LIMIT");
  const atBound = `n42${"2".repeat(MAX_I105_PAYLOAD_SYMBOLS - 1)}`;
  assert.equal(codeOf(() => AccountIdBytes.fromI105(atBound)), "ERR_CHECKSUM_MISMATCH");
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(atBound, 42)), "ERR_CHECKSUM_MISMATCH");
});

test("one long reading is converted: the expected one, else the first", () => {
  // The payload after n42 is a valid checksum over 60 bytes with the retired header 0x02; the
  // readings n4, n429 and n4294 fail their checksum. Every reading is long, so which one is
  // converted decides the error.
  const literal = "n4294YGqhuﾀｿybｹｴjTﾍｹﾒﾂﾀbﾒｾﾛRVｹｷｺ1VﾂNｱC2AEｻpgPRﾀﾗfYvｵ7oﾍｶxｺｹﾆｷWｻDYGKhNBﾙﾉkpPQ9SQW";
  assert.equal([...literal].length - 3, 77);
  assert.equal(codeOf(() => AccountIdBytes.fromI105(literal)), "ERR_CHECKSUM_MISMATCH");
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(literal, 42)), "ERR_INVALID_NORM_VERSION");
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(literal, 4)), "ERR_CHECKSUM_MISMATCH");
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(literal, 7)), "ERR_CHECKSUM_MISMATCH");
});

test("a numeric retired literal reports its normalization version", () => {
  // N7 under the sentinel n123: n1 and n12 fail their checksum, n123 decodes to the retired
  // header byte. The expected reading's text error comes first, then parser errors.
  const retired = negative("N7").input;
  assert.ok(retired.startsWith("sora"));
  const respelled = retired.replace("sora", "n123");
  assert.equal(codeOf(() => AccountIdBytes.fromI105(respelled)), "ERR_INVALID_NORM_VERSION");
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(respelled, 123)), "ERR_INVALID_NORM_VERSION");
  assert.equal(codeOf(() => AccountIdBytes.fromI105ForDiscriminant(respelled, 1)), "ERR_CHECKSUM_MISMATCH");
  // n753 spells the named chain sora as a number, so it is no reading.
  assert.equal(codeOf(() => AccountIdBytes.fromI105(retired.replace("sora", "n753"))), "ERR_CHECKSUM_MISMATCH");
});

test("IDs order by their bytes and hand out copies", () => {
  const ids = FIXTURE.positive.map((vector) => AccountIdBytes.parse(hex(vector.id_hex)));
  const sorted = [...ids].sort((left, right) => left.compare(right));
  assert.equal(sorted.filter((id) => id.accountClass === AccountIdClass.SINGLE_KEY).length, 6);
  assert.equal(sorted.slice(0, 6).every((id) => id.accountClass === AccountIdClass.SINGLE_KEY), true);
  assert.equal(sorted.at(-1).accountClass, AccountIdClass.PROTOCOL);

  const id = ids[0];
  const bytes = id.bytes;
  bytes[0] = 0xff;
  assert.equal(id.bytes[0], AccountIdClass.SINGLE_KEY.header);
  const source = hex(FIXTURE.positive[0].id_hex);
  const parsed = AccountIdBytes.parse(source);
  source[2] ^= 1;
  assert.ok(parsed.equals(id));
  assert.throws(() => new AccountIdBytes({}, source), TypeError);
  assert.equal(String(id), `AccountIdBytes(${FIXTURE.positive[0].canonical_hex})`);
});
