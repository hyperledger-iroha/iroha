import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import {
  AtomicPrivateSettlementAuthV1,
  AtomicPrivateSettlementIdentifierV1,
  AtomicPrivateSettlementOperationV1,
  AtomicPrivateSettlementPreparedRequestV1,
  AtomicPrivateSettlementToriiClientV1,
  AtomicPrivateSettlementToriiErrorV1,
} from "../src/atomicPrivateSettlement.js";
import {
  parseStrictIntegerJsonWithBoundedString,
  parseStrictLosslessIntegerJson,
} from "../src/strictLosslessJson.js";

const fixture = JSON.parse(
  readFileSync(
    new URL(
      "../../../fixtures/norito_rpc/atomic_private_settlement_sdk_v1.json",
      import.meta.url,
    ),
    "utf8",
  ),
);

const textEncoder = new TextEncoder();

function jsonBytes(value) {
  return textEncoder.encode(JSON.stringify(value));
}

function response(bodyValue, target, overrides = {}) {
  const retained = bodyValue instanceof Uint8Array ? bodyValue.slice() : jsonBytes(bodyValue);
  const headers = new Headers({
    "content-length": String(retained.byteLength),
    "content-type": "application/json",
    ...(overrides.headers ?? {}),
  });
  let delivered = false;
  let cancelled = false;
  return {
    body: {
      async cancel() {
        cancelled = true;
      },
      getReader() {
        return {
          async cancel() {
            cancelled = true;
          },
          async read() {
            if (delivered) return { done: true, value: undefined };
            delivered = true;
            return { done: false, value: retained.slice() };
          },
        };
      },
    },
    headers,
    ok: overrides.ok ?? true,
    redirected: overrides.redirected ?? false,
    status: overrides.status ?? 200,
    url: overrides.url ?? target,
    get cancelled() {
      return cancelled;
    },
  };
}

function sponsorHeaders() {
  return {
    "x-iroha-account": "sponsor@network",
    "x-iroha-signature": "signature",
    "x-iroha-timestamp-ms": "1234",
    "x-iroha-nonce": "nonce",
    "x-iroha-public-key": Buffer.alloc(32, 7).toString("base64"),
  };
}

function roleHeaders() {
  return {
    "x-iroha-operator-public-key": "public-key",
    "x-iroha-operator-timestamp-ms": "1234",
    "x-iroha-operator-nonce": "nonce",
    "x-iroha-operator-signature": "signature",
  };
}

function acceptingNativeVerifier(calls = undefined) {
  return {
    privateSettlementAuditApprovalSignatureDomainV1() {
      return new TextEncoder().encode(
        "iroha:nexus:private-settlement:audit-approval-signature:v1\0",
      );
    },
    privateSettlementVerifyCommitteeProofResponseV1(...arguments_) {
      calls?.committee.push(arguments_);
    },
    privateSettlementVerifyAuditorCapsuleResponseWithRequestV1(...arguments_) {
      calls?.capsule.push(arguments_);
    },
    privateSettlementVerifyAuditApprovalResponseV1(...arguments_) {
      calls?.approval.push(arguments_);
    },
  };
}

function cloneJson(value) {
  return JSON.parse(JSON.stringify(value));
}

function attestationNetworkId() {
  return fixture.responses.auditor_capsule.responder_attestation.body.network_id;
}

function leb128Hex(value) {
  const bytes = [];
  let remaining = value;
  do {
    const low = remaining & 0x7f;
    remaining = Math.floor(remaining / 128);
    bytes.push(remaining === 0 ? low : low | 0x80);
  } while (remaining !== 0);
  return Buffer.from(bytes).toString("hex");
}

// Canonical ML-DSA-65 PeerId: multicodec 0xee and the payload length as
// lowercase LEB128 hex, then the 1952-byte key in uppercase hex.
function mlDsa65Responder({ prefix = "ml-dsa:", fill = 0x5a } = {}) {
  const payload = Buffer.alloc(1952, fill).toString("hex").toUpperCase();
  return `${prefix}${leb128Hex(0xee)}${leb128Hex(1952)}${payload}`;
}

function memberSignature(suite, length) {
  return { suite, signature: { bytes: Buffer.alloc(length, 1).toString("base64") } };
}

function withResponder(valid, responder, signature) {
  const candidate = cloneJson(valid);
  candidate.responder_attestation.body.responder = responder;
  candidate.responder_attestation.signature = signature;
  return candidate;
}

// Suite-tagged signatures the syntax preflight refuses before native verification.
function malformedMemberSignatureCandidates(valid) {
  const blsResponder = valid.responder_attestation.body.responder;
  const blsBytes = valid.responder_attestation.signature.signature.bytes;
  const mlDsa = memberSignature("ml_dsa65", 3309);
  const candidates = [];
  for (const signature of [
    // The bare base64 string used before suite tags.
    blsBytes,
    "AQ==",
    null,
    [],
    { suite: "ml_dsa87", signature: { bytes: blsBytes } },
    { suite: "BLS_NORMAL", signature: { bytes: blsBytes } },
    { suite: 1, signature: { bytes: blsBytes } },
    { suite: "bls_normal", signature: { bytes: blsBytes }, extra: 1 },
    { suite: "bls_normal" },
    { signature: { bytes: blsBytes } },
    { suite: "bls_normal", signature: { bytes: blsBytes, extra: 1 } },
    { suite: "bls_normal", signature: {} },
    { suite: "bls_normal", signature: blsBytes },
    memberSignature("bls_normal", 95),
    memberSignature("bls_normal", 97),
    memberSignature("bls_normal", 3309),
    // Non-canonical alphabets and spellings of 96 bytes.
    { suite: "bls_normal", signature: { bytes: `${blsBytes.slice(0, -1)}-` } },
    { suite: "bls_normal", signature: { bytes: `${blsBytes.slice(0, -1)}_` } },
    { suite: "bls_normal", signature: { bytes: ` ${blsBytes.slice(1)}` } },
    { suite: "bls_normal", signature: { bytes: `${blsBytes.slice(0, -4)}AQE=` } },
  ]) {
    candidates.push(withResponder(valid, blsResponder, signature));
  }
  for (const signature of [
    memberSignature("ml_dsa65", 3308),
    memberSignature("ml_dsa65", 3310),
    memberSignature("ml_dsa65", 96),
    { suite: "ml_dsa65", signature: { bytes: `${mlDsa.signature.bytes.slice(0, -1)}_` } },
    { suite: "ml_dsa65", signature: { bytes: `${mlDsa.signature.bytes.slice(0, -4)}AQE=` } },
  ]) {
    candidates.push(withResponder(valid, mlDsa65Responder(), signature));
  }
  // The responder key must be in the signature's suite.
  candidates.push(withResponder(valid, blsResponder, mlDsa));
  candidates.push(withResponder(valid, mlDsa65Responder(), memberSignature("bls_normal", 96)));
  for (const responder of [
    mlDsa65Responder({ prefix: "ml-dsa-87:" }),
    mlDsa65Responder({ prefix: "bls_normal:" }),
    mlDsa65Responder({ fill: 0 }),
    mlDsa65Responder().toLowerCase(),
    mlDsa65Responder().slice(0, -2),
    ` ${mlDsa65Responder()}`,
  ]) {
    candidates.push(withResponder(valid, responder, mlDsa));
  }
  return candidates;
}

function auditApprovalRequest(networkId = attestationNetworkId()) {
  return new AtomicPrivateSettlementPreparedRequestV1(
    AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
    JSON.stringify({
      audit_policy: fixture.responses.auditor_capsule.access_audit_policy,
      approval: {
        body: {
          version: 1,
          network_id: networkId,
          bundle_id: fixture.identifiers.bundle_json,
          leg_ordinal: 0,
          route: cloneJson(fixture.responses.audit_approval.committee_authority.route),
          auditor_id: "auditor-test",
          audit_policy_digest: fixture.identifiers.payload_json,
          audit_key_epoch: 1,
          statement_digest: fixture.identifiers.payload_json,
          proof_digest: fixture.identifiers.payload_json,
          capsule_digest: fixture.identifiers.payload_json,
          delta_digest: fixture.identifiers.payload_json,
          anchor_root: "11".repeat(32),
          authority_digest:
            fixture.responses.audit_approval.responder_attestation.body.authority_digest,
          authority_context_height: 100,
          expiry_height: 200,
        },
        signature: "opaque-native-signature",
      },
    }),
  );
}

function auditorCapsuleRequest() {
  return new AtomicPrivateSettlementPreparedRequestV1(
    AtomicPrivateSettlementOperationV1.AUDITOR_CAPSULE,
    JSON.stringify({
      audit_policy: fixture.responses.auditor_capsule.access_audit_policy,
    }),
  );
}

test("shared fixture pins the complete JavaScript operation catalog", () => {
  assert.equal(fixture.fixture_kind, "norito_json_transport_contract_v1");
  assert.equal(fixture.version, 1);
  const routes = [...fixture.request_routes, ...fixture.retained_read_routes];
  for (const expected of routes) {
    const actual = AtomicPrivateSettlementOperationV1[expected.operation];
    assert.ok(actual, `missing operation ${expected.operation}`);
    assert.equal(actual.path, expected.path);
    assert.equal(actual.auth, AtomicPrivateSettlementAuthV1[expected.auth]);
    assert.deepEqual(actual.topLevelFields, expected.top_level_fields);
  }
  assert.equal(
    Object.keys(AtomicPrivateSettlementOperationV1).length,
    routes.length,
  );
});

test("settlement identifiers enforce marker, checksum, and canonical literals", () => {
  const fromHex = new AtomicPrivateSettlementIdentifierV1(fixture.identifiers.bundle_hex);
  const fromLiteral = new AtomicPrivateSettlementIdentifierV1(fixture.identifiers.bundle_json);
  assert.equal(fromHex.pathComponent, fixture.identifiers.bundle_hex);
  assert.equal(fromHex.jsonLiteral, fixture.identifiers.bundle_json);
  assert.equal(fromLiteral.pathComponent, fromHex.pathComponent);
  assert.throws(
    () => new AtomicPrivateSettlementIdentifierV1("22".repeat(32)),
    /marker bit/u,
  );
  assert.throws(
    () => new AtomicPrivateSettlementIdentifierV1(`${fixture.identifiers.bundle_json.slice(0, -1)}0`),
    /checksum/u,
  );
  assert.throws(
    () => new AtomicPrivateSettlementIdentifierV1(fixture.identifiers.payload_json.toLowerCase()),
    /canonical Norito hash literal/u,
  );
});

test("prepared requests are operation-bound, strict, redacted, and erasable", () => {
  const prepared = new AtomicPrivateSettlementPreparedRequestV1(
    AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
    '{"audit_policy":{},"approval":{"signature":"canary-secret"}}',
  );
  assert.match(prepared.toString(), /body=\[REDACTED\]/u);
  assert.doesNotMatch(prepared.toString(), /canary-secret/u);
  assert.notEqual(prepared.bytes(), prepared.bytes());
  prepared.close();
  assert.throws(() => prepared.bytes(), /closed/u);

  assert.throws(
    () => new AtomicPrivateSettlementPreparedRequestV1(
      AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
      '{"approval":{},"approval":{}}',
    ),
    /duplicate/u,
  );
  assert.throws(
    () => new AtomicPrivateSettlementPreparedRequestV1(
      AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
      '{"transaction":{}}',
    ),
    /unexpected public fields/u,
  );
});

test("exact-route client binds sponsor requests and validates leg identity", async () => {
  const calls = [];
  const fetchImpl = async (target, options) => {
    calls.push({ target, options, body: options.body?.slice() });
    return response(fixture.responses.leg_status, target);
  };
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    fetchImpl,
    sponsorHeaderProvider(request) {
      assert.equal(request.method, "GET");
      assert.equal(request.body.byteLength, 0);
      return sponsorHeaders();
    },
  });
  const result = await client.getLegStatus(fixture.identifiers.payload_hex);
  assert.match(result.toString(), /body=\[REDACTED\]/u);
  assert.deepEqual(
    JSON.parse(new TextDecoder().decode(result.bytes())),
    fixture.responses.leg_status,
  );
  assert.equal(calls.length, 1);
  assert.equal(
    calls[0].target,
    `https://torii.example/v1/nexus/private-settlements/legs/${fixture.identifiers.payload_hex}/status`,
  );
  assert.equal(calls[0].options.redirect, "error");
  assert.equal(calls[0].options.credentials, "omit");
  assert.equal(calls[0].options.headers["Accept-Encoding"], "identity");
  assert.equal(calls[0].options.headers["x-iroha-signature"], "signature");
  assert.equal("Authorization" in calls[0].options.headers, false);
  result.close();
  assert.throws(() => result.bytes(), /closed/u);
});

test("leg status retains the original bytes when the transport reuses its buffer", async () => {
  const original = jsonBytes(fixture.responses.leg_status);
  const chunk = Buffer.from(original);
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: sponsorHeaders,
    async fetchImpl(target) {
      const reply = response(original, target);
      reply.body = new ReadableStream({
        start(controller) { controller.enqueue(chunk); },
        pull(controller) {
          chunk.set(jsonBytes({ ...fixture.responses.leg_status, leg_ordinal: 1 }));
          controller.close();
        },
      }, { highWaterMark: 0 });
      return reply;
    },
  });
  const result = await client.getLegStatus(fixture.identifiers.payload_hex);
  assert.deepEqual(result.bytes(), original);
  result.close();
});

test("sponsor phase-certificate recovery is path-bound and strictly allowlisted", async () => {
  const calls = [];
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider(request) {
      assert.equal(request.method, "GET");
      assert.equal(request.body.byteLength, 0);
      return sponsorHeaders();
    },
    async fetchImpl(target, options) {
      calls.push({ target, options });
      return response(fixture.responses.phase_certificates, target);
    },
  });

  const result = await client.getPhaseCertificates(fixture.identifiers.payload_hex);

  assert.deepEqual(
    JSON.parse(new TextDecoder().decode(result.bytes())),
    fixture.responses.phase_certificates,
  );
  assert.match(result.toString(), /body=\[REDACTED\]/u);
  assert.equal(
    calls[0].target,
    `https://torii.example/v1/nexus/private-settlements/legs/${fixture.identifiers.payload_hex}/phase-certificates`,
  );
  assert.equal(calls[0].options.headers["x-iroha-signature"], "signature");
  assert.equal("x-iroha-operator-signature" in calls[0].options.headers, false);

  const missing = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: sponsorHeaders,
    async fetchImpl(target) {
      const body = { ...fixture.responses.phase_certificates };
      delete body.commit_certificate;
      return response(body, target);
    },
  });
  await assert.rejects(
    () => missing.getPhaseCertificates(fixture.identifiers.payload_hex),
    /response is invalid/u,
  );

  const nonObject = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: sponsorHeaders,
    async fetchImpl(target) {
      return response({
        ...fixture.responses.phase_certificates,
        prepare_certificate: [],
      }, target);
    },
  });
  await assert.rejects(
    () => nonObject.getPhaseCertificates(fixture.identifiers.payload_hex),
    /response is invalid/u,
  );

  const leaked = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: sponsorHeaders,
    async fetchImpl(target) {
      return response({
        ...fixture.responses.phase_certificates,
        plaintext: "LEAK_CANARY",
      }, target);
    },
  });
  await assert.rejects(
    () => leaked.getPhaseCertificates(fixture.identifiers.payload_hex),
    (error) => {
      assert.match(error.message, /response is invalid/u);
      assert.doesNotMatch(error.message, /LEAK_CANARY/u);
      return true;
    },
  );
});

test("native-prepared request bytes are isolated from signer mutation", async () => {
  const prepared = new AtomicPrivateSettlementPreparedRequestV1(
    AtomicPrivateSettlementOperationV1.LEG_UPLOAD,
    '{"manifest":{},"audit_policy":{},"committee_authority":{},"payload":{}}',
  );
  const original = prepared.bytes();
  let transported;
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider(request) {
      request.body.fill(0);
      return sponsorHeaders();
    },
    async fetchImpl(target, options) {
      transported = options.body.slice();
      return response({
        bundle_id: fixture.identifiers.bundle_json,
        payload_digest: fixture.identifiers.payload_json,
        leg_ordinal: 0,
        disposition: { result: "stored", value: null },
        lifecycle: { status: "collecting", value: null },
      }, target);
    },
  });
  await client.uploadLeg(prepared);
  assert.deepEqual(transported, original);
  assert.deepEqual(prepared.bytes(), original);
});

test("bundle admission response is nonterminal and exact", async () => {
  const request = new AtomicPrivateSettlementPreparedRequestV1(
    AtomicPrivateSettlementOperationV1.BUNDLE_SUBMIT,
    '{"transaction":{}}',
  );
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: sponsorHeaders,
    async fetchImpl(target) {
      return response(fixture.responses.bundle_submit, target, { status: 202 });
    },
  });
  const admitted = await client.submitBundle(request);
  assert.deepEqual(
    JSON.parse(new TextDecoder().decode(admitted.bytes())),
    fixture.responses.bundle_submit,
  );
  assert.equal("lifecycle" in fixture.responses.bundle_submit, false);
});

test("bundle admission rejects malformed identifiers, heights, and fields", async () => {
  const request = new AtomicPrivateSettlementPreparedRequestV1(
    AtomicPrivateSettlementOperationV1.BUNDLE_SUBMIT,
    '{"transaction":{}}',
  );
  const valid = fixture.responses.bundle_submit;
  const wrongStatusClient = new AtomicPrivateSettlementToriiClientV1(
    "https://torii.example",
    {
      sponsorHeaderProvider: sponsorHeaders,
      async fetchImpl(target) {
        return response(valid, target, { status: 200 });
      },
    },
  );
  await assert.rejects(
    () => wrongStatusClient.submitBundle(request),
    /response status is invalid/u,
  );

  const malformed = [
    { ...valid, bundle_id: fixture.identifiers.bundle_hex },
    { ...valid, bundle_id: 1 },
    { ...valid, carrier_id: `${fixture.identifiers.payload_json.slice(0, -1)}0` },
    { ...valid, carrier_id: null },
    { ...valid, accepted_at_height: true },
    { ...valid, accepted_at_height: -1 },
    { ...valid, accepted_at_height: String(valid.accepted_at_height) },
    { ...valid, accepted_at_height: 1.5 },
    { ...valid, lifecycle: { status: "finalized", value: null } },
    { bundle_id: valid.bundle_id, accepted_at_height: valid.accepted_at_height },
  ];
  for (const candidate of malformed) {
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      sponsorHeaderProvider: sponsorHeaders,
      async fetchImpl(target) {
        return response(candidate, target, { status: 202 });
      },
    });
    await assert.rejects(
      () => client.submitBundle(request),
      /atomic private settlement response is invalid/u,
    );
  }

  const maxHeightResponse = jsonBytes({
    ...valid,
    accepted_at_height: 0,
  });
  const text = new TextDecoder().decode(maxHeightResponse)
    .replace('"accepted_at_height":0', '"accepted_at_height":18446744073709551615');
  const maxHeightClient = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: sponsorHeaders,
    async fetchImpl(target) {
      return response(new TextEncoder().encode(text), target, { status: 202 });
    },
  });
  await maxHeightClient.submitBundle(request);

  const overflow = text.replace("18446744073709551615", "18446744073709551616");
  const overflowClient = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: sponsorHeaders,
    async fetchImpl(target) {
      return response(new TextEncoder().encode(overflow), target, { status: 202 });
    },
  });
  await assert.rejects(
    () => overflowClient.submitBundle(request),
    /atomic private settlement response is invalid/u,
  );
});

test("role and public queries use disjoint authentication policies", async () => {
  const payloadPath = fixture.identifiers.payload_hex;
  const bundlePath = fixture.identifiers.bundle_hex;
  const seen = [];
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    networkId: attestationNetworkId(),
    nativeVerifier: acceptingNativeVerifier(),
    async fetchImpl(target, options) {
      seen.push({ target, headers: options.headers });
      if (target.endsWith("/audit-approvals")) {
        return response(fixture.responses.audit_approval, target);
      }
      if (target.endsWith("/receipt")) {
        return response(fixture.responses.receipt_pending, target);
      }
      return response(fixture.responses.bundle_status_aborted, target);
    },
  });
  const approval = auditApprovalRequest();
  await client.submitAuditApproval(payloadPath, approval, {
    roleHeaderProvider: roleHeaders,
  });
  await client.getBundleStatus(bundlePath);
  await client.getBundleReceipt(bundlePath);
  assert.equal(seen[0].headers["x-iroha-operator-signature"], "signature");
  assert.equal("x-iroha-account" in seen[1].headers, false);
  assert.equal("x-iroha-operator-signature" in seen[1].headers, false);
  assert.equal("x-iroha-account" in seen[2].headers, false);

  const wrongStatusClient = new AtomicPrivateSettlementToriiClientV1(
    "https://torii.example",
    {
      async fetchImpl(target) {
        return response(fixture.responses.receipt_pending, target, { status: 201 });
      },
    },
  );
  await assert.rejects(
    () => wrongStatusClient.getBundleReceipt(bundlePath),
    /response status is invalid/u,
  );
});

test("public receipt accepts exact pending, finalized manifest, and aborted identifiers", async () => {
  // Terminal fixtures check transport shape and identity, not certificate validity.
  for (const name of ["receipt_pending", "receipt_finalized", "receipt_aborted"]) {
    const wire = fixture.responses[name];
    let requestHeaders;
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      async fetchImpl(target, options) {
        requestHeaders = options.headers;
        return response(wire, target);
      },
    });
    const actual = await client.getBundleReceipt(fixture.identifiers.bundle_hex);
    assert.deepEqual(actual.bytes(), jsonBytes(wire));
    assert.equal("x-iroha-account" in requestHeaders, false);
    assert.equal("x-iroha-operator-signature" in requestHeaders, false);
    actual.close();
  }
});

test("public receipt rejects removed pending lifecycle and unexpected value fields", async () => {
  const bundle = fixture.identifiers.bundle_json;
  const invalid = [
    ...["collecting", "audited", "prepared", "commit_certified", "finalized", "aborted", "expired"]
      .map((status) => ({ status: "pending", value: {
        bundle_id: bundle, lifecycle: { status, value: null },
      } })),
    { status: "pending", value: { bundle_id: bundle, memo: "RECEIPT_PRIVATE_CANARY" } },
    { status: "pending", value: {} },
    { status: "pending", value: { bundle_id: fixture.identifiers.payload_json } },
    { status: "pending", value: { bundle_id: null } },
    { status: "pending", value: null },
    { status: "pending", value: [] },
    { status: "unknown", value: { bundle_id: bundle } },
    { ...fixture.responses.receipt_pending, lifecycle: null },
  ];
  const duplicate = jsonBytes(fixture.responses.receipt_pending);
  const duplicateText = new TextDecoder().decode(duplicate)
    .replace('"bundle_id":', '"bundle_id":"RECEIPT_PRIVATE_CANARY","bundle_id":');
  invalid.push(textEncoder.encode(duplicateText));
  for (const wire of invalid) {
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      async fetchImpl(target) { return response(wire, target); },
    });
    await assert.rejects(() => client.getBundleReceipt(fixture.identifiers.bundle_hex), (error) => {
      assert(error instanceof AtomicPrivateSettlementToriiErrorV1);
      assert.match(error.message, /response is invalid/u);
      assert.doesNotMatch(String(error), /RECEIPT_PRIVATE_CANARY/u);
      return true;
    });
  }
});

test("public receipt finalized binding rejects root aliases and substituted manifests", async () => {
  const valid = fixture.responses.receipt_finalized;
  const value = valid.value;
  const bundle = fixture.identifiers.bundle_json;
  const { manifest: _manifest, ...withoutManifest } = value;
  const invalidValues = [
    { ...withoutManifest, bundle_id: bundle },
    { ...value, bundle_id: bundle },
    { ...value, manifest: null },
    { ...value, manifest: [] },
    { ...value, manifest: {} },
    { ...value, manifest: { bundle_id: fixture.identifiers.payload_json } },
    { ...value, manifest: { bundle_id: null } },
  ];
  const invalid = invalidValues.map((bad) => ({ status: "finalized", value: bad }));
  invalid.push({ ...fixture.responses.receipt_aborted, value: {
    ...fixture.responses.receipt_aborted.value, bundle_id: fixture.identifiers.payload_json,
  } });
  for (const wire of invalid) {
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      async fetchImpl(target) { return response(wire, target); },
    });
    await assert.rejects(() => client.getBundleReceipt(fixture.identifiers.bundle_hex),
      /response is invalid/u);
  }
});

test("public receipt keeps HTTP 404 and transport failures distinct from pending", async () => {
  for (const code of ["not_found", "private_settlement_unavailable"]) {
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      async fetchImpl(target) {
        return response(fixture.responses.receipt_pending, target, {
          ok: false, status: 404, headers: { "x-iroha-reject-code": code },
        });
      },
    });
    await assert.rejects(() => client.getBundleReceipt(fixture.identifiers.bundle_hex), /HTTP 404/u);
  }
  const failed = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    async fetchImpl() { throw new Error("connection failed"); },
  });
  await assert.rejects(() => failed.getBundleReceipt(fixture.identifiers.bundle_hex),
    /request failed/u);
});

test("auditor capsule requires one exact nonzero authoritative height", async () => {
  const valid = fixture.responses.auditor_capsule;
  assert.notEqual(attestationNetworkId(), fixture.identifiers.payload_json);
  const nativeCalls = { committee: [], capsule: [], approval: [] };
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    networkId: attestationNetworkId(),
    nativeVerifier: acceptingNativeVerifier(nativeCalls),
    async fetchImpl(target) {
      return response(valid, target);
    },
  });
  const capsuleRequest = auditorCapsuleRequest();
  const received = await client.getAuditorCapsule(
    fixture.identifiers.payload_hex,
    capsuleRequest,
    { roleHeaderProvider: roleHeaders },
  );
  assert.deepEqual(
    JSON.parse(new TextDecoder().decode(received.bytes())),
    valid,
  );
  assert.equal(nativeCalls.capsule.length, 1);
  assert.deepEqual(
    nativeCalls.capsule[0].map((value) => (
      value instanceof Uint8Array ? Buffer.from(value).toString("hex") : value
    )),
    [
      Buffer.from(jsonBytes(valid)).toString("hex"),
      Buffer.from(capsuleRequest.bytes()).toString("hex"),
      attestationNetworkId().slice(5, 69).toLowerCase(),
      fixture.identifiers.payload_hex,
      roleHeaders()["x-iroha-operator-public-key"],
    ],
  );

  const invalidHeights = [true, 0, -1, 1.5, "105", 18446744073709551616n];
  for (const authoritativeHeight of invalidHeights) {
    const invalid = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      networkId: attestationNetworkId(),
      nativeVerifier: acceptingNativeVerifier(),
      async fetchImpl(target) {
        const body = { ...valid, authoritative_height: authoritativeHeight };
        if (typeof authoritativeHeight === "bigint") {
          const encoded = JSON.stringify(valid).replace(
            '"authoritative_height":105',
            `"authoritative_height":${authoritativeHeight}`,
          );
          return response(new TextEncoder().encode(encoded), target);
        }
        return response(body, target);
      },
    });
    await assert.rejects(
      () => invalid.getAuditorCapsule(
        fixture.identifiers.payload_hex,
        auditorCapsuleRequest(),
        { roleHeaderProvider: roleHeaders },
      ),
      /atomic private settlement response is invalid/u,
    );
  }
});

test("auditor capsule attestation rejects substitutions and malformed scalar types", async () => {
  const valid = fixture.responses.auditor_capsule;
  const candidates = [];
  for (const [field, replacement] of [
    ["network_id", fixture.identifiers.payload_json],
    ["payload_digest", fixture.identifiers.bundle_json],
    ["view_digest", fixture.identifiers.payload_hex],
    ["authority_digest", fixture.identifiers.payload_hex],
    ["responder", ""],
    ["version", true],
    ["lifecycle_code", true],
  ]) {
    const candidate = cloneJson(valid);
    candidate.responder_attestation.body[field] = replacement;
    candidates.push(candidate);
  }

  candidates.push(...malformedMemberSignatureCandidates(valid));

  const booleanHeight = cloneJson(valid);
  booleanHeight.authoritative_height = 1;
  booleanHeight.responder_attestation.body.authoritative_height = true;
  candidates.push(booleanHeight);

  const manifestNetwork = cloneJson(valid);
  manifestNetwork.manifest.network_id = fixture.identifiers.payload_json;
  candidates.push(manifestNetwork);

  for (const candidate of candidates) {
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      networkId: attestationNetworkId(),
      nativeVerifier: acceptingNativeVerifier(),
      async fetchImpl(target) {
        return response(candidate, target);
      },
    });
    await assert.rejects(
      () => client.getAuditorCapsule(
        fixture.identifiers.payload_hex,
        auditorCapsuleRequest(),
        { roleHeaderProvider: roleHeaders },
      ),
      /atomic private settlement response is invalid/u,
    );
  }

  const wrongContext = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    networkId: fixture.identifiers.payload_json,
    nativeVerifier: acceptingNativeVerifier(),
    async fetchImpl(target) {
      return response(valid, target);
    },
  });
  await assert.rejects(
    () => wrongContext.getAuditorCapsule(
      fixture.identifiers.payload_hex,
      auditorCapsuleRequest(),
      { roleHeaderProvider: roleHeaders },
    ),
    /response is invalid/u,
  );

  let fetched = false;
  const unconfigured = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    async fetchImpl() {
      fetched = true;
      throw new Error("must not fetch");
    },
  });
  await assert.rejects(
    () => unconfigured.getAuditorCapsule(
      fixture.identifiers.payload_hex,
      auditorCapsuleRequest(),
      { roleHeaderProvider: roleHeaders },
    ),
    /configured settlement networkId/u,
  );
  assert.equal(fetched, false);
});

test("approval acknowledgement binds the prepared request and rejects substitutions", async () => {
  const valid = fixture.responses.audit_approval;
  const nativeCalls = { committee: [], capsule: [], approval: [] };
  const validClient = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    networkId: attestationNetworkId(),
    nativeVerifier: acceptingNativeVerifier(nativeCalls),
    async fetchImpl(target) {
      return response(valid, target);
    },
  });
  const request = auditApprovalRequest();
  const received = await validClient.submitAuditApproval(
    fixture.identifiers.payload_hex,
    request,
    { roleHeaderProvider: roleHeaders },
  );
  assert.deepEqual(JSON.parse(new TextDecoder().decode(received.bytes())), valid);
  assert.equal(nativeCalls.approval.length, 1);
  assert.deepEqual(
    nativeCalls.approval[0].map((value) => (
      value instanceof Uint8Array ? Buffer.from(value).toString("hex") : value
    )),
    [
      Buffer.from(jsonBytes(valid)).toString("hex"),
      Buffer.from(request.bytes()).toString("hex"),
      attestationNetworkId().slice(5, 69).toLowerCase(),
      fixture.identifiers.payload_hex,
      roleHeaders()["x-iroha-operator-public-key"],
    ],
  );

  const candidates = [];
  for (const [field, replacement] of [
    ["network_id", fixture.identifiers.payload_json],
    ["payload_digest", fixture.identifiers.bundle_json],
    ["approval_digest", fixture.identifiers.payload_hex],
    ["acknowledgement_digest", fixture.identifiers.payload_hex],
    ["authority_digest", fixture.identifiers.payload_hex],
    ["responder", ""],
    ["version", true],
    ["lifecycle_code", true],
  ]) {
    const candidate = cloneJson(valid);
    candidate.responder_attestation.body[field] = replacement;
    candidates.push(candidate);
  }

  candidates.push(...malformedMemberSignatureCandidates(valid));

  const booleanHeight = cloneJson(valid);
  booleanHeight.authoritative_height = 1;
  booleanHeight.responder_attestation.body.authoritative_height = true;
  candidates.push(booleanHeight);

  for (const [field, replacement] of [
    ["bundle_id", fixture.identifiers.payload_json],
    ["payload_digest", fixture.identifiers.bundle_json],
    ["leg_ordinal", true],
    ["leg_ordinal", 255],
    ["collected", true],
    ["required", true],
    ["newly_recorded", 1],
  ]) {
    const candidate = cloneJson(valid);
    candidate[field] = replacement;
    candidates.push(candidate);
  }

  const wrongDataspace = cloneJson(valid);
  wrongDataspace.committee_authority.route.dataspace_id = 8;
  candidates.push(wrongDataspace);

  for (const [field, replacement] of [
    ["lane_id", 4],
    ["lane_incarnation", fixture.identifiers.bundle_json],
  ]) {
    const wrongRoute = cloneJson(valid);
    wrongRoute.committee_authority.route[field] = replacement;
    candidates.push(wrongRoute);
  }

  const wrongAuthority = cloneJson(valid);
  wrongAuthority.responder_attestation.body.authority_digest = fixture.identifiers.bundle_json;
  candidates.push(wrongAuthority);

  const expired = cloneJson(valid);
  expired.authoritative_height = 201;
  expired.responder_attestation.body.authoritative_height = 201;
  candidates.push(expired);

  for (const candidate of candidates) {
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      networkId: attestationNetworkId(),
      nativeVerifier: acceptingNativeVerifier(),
      async fetchImpl(target) {
        return response(candidate, target);
      },
    });
    await assert.rejects(
      () => client.submitAuditApproval(
        fixture.identifiers.payload_hex,
        auditApprovalRequest(),
        { roleHeaderProvider: roleHeaders },
      ),
      /atomic private settlement response is invalid/u,
    );
  }

  let fetched = false;
  const mismatchedRequest = new AtomicPrivateSettlementToriiClientV1(
    "https://torii.example",
    {
      networkId: attestationNetworkId(),
      async fetchImpl() {
        fetched = true;
        throw new Error("must not fetch");
      },
    },
  );
  await assert.rejects(
    () => mismatchedRequest.submitAuditApproval(
      fixture.identifiers.payload_hex,
      auditApprovalRequest(fixture.identifiers.payload_json),
      { roleHeaderProvider: roleHeaders },
    ),
    /differs from the configured networkId/u,
  );
  assert.equal(fetched, false);
});

test("responder attestations admit an ML-DSA-65 member signature from an ML-DSA-65 responder", async () => {
  const signature = memberSignature("ml_dsa65", 3309);
  assert.equal(signature.signature.bytes.length, 4412);
  for (const responder of [mlDsa65Responder(), mlDsa65Responder({ prefix: "" })]) {
    const capsule = withResponder(fixture.responses.auditor_capsule, responder, signature);
    const approval = withResponder(fixture.responses.audit_approval, responder, signature);
    const nativeCalls = { committee: [], capsule: [], approval: [] };
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      networkId: attestationNetworkId(),
      nativeVerifier: acceptingNativeVerifier(nativeCalls),
      async fetchImpl(target) {
        return response(target.endsWith("/audit-capsule") ? capsule : approval, target);
      },
    });
    const receivedCapsule = await client.getAuditorCapsule(
      fixture.identifiers.payload_hex,
      auditorCapsuleRequest(),
      { roleHeaderProvider: roleHeaders },
    );
    assert.deepEqual(JSON.parse(new TextDecoder().decode(receivedCapsule.bytes())), capsule);
    const receivedApproval = await client.submitAuditApproval(
      fixture.identifiers.payload_hex,
      auditApprovalRequest(),
      { roleHeaderProvider: roleHeaders },
    );
    assert.deepEqual(JSON.parse(new TextDecoder().decode(receivedApproval.bytes())), approval);
    assert.equal(nativeCalls.capsule.length, 1);
    assert.equal(nativeCalls.approval.length, 1);
  }
});

test("an approval body naming a successor root pair fails closed before fetch", async () => {
  // The approval binds the leg's anchor root only; validators append at finalization.
  const parsed = JSON.parse(new TextDecoder().decode(auditApprovalRequest().bytes()));
  const { anchor_root: anchorRoot, ...rest } = parsed.approval.body;
  const variants = [
    { ...rest, old_root: anchorRoot, new_root: "22".repeat(32) },
    { ...parsed.approval.body, new_root: "22".repeat(32) },
  ];
  for (const body of variants) {
    let fetched = false;
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      networkId: attestationNetworkId(),
      async fetchImpl() {
        fetched = true;
        throw new Error("must not fetch");
      },
    });
    const request = new AtomicPrivateSettlementPreparedRequestV1(
      AtomicPrivateSettlementOperationV1.AUDIT_APPROVAL,
      JSON.stringify({ ...parsed, approval: { ...parsed.approval, body } }),
    );
    await assert.rejects(
      () => client.submitAuditApproval(
        fixture.identifiers.payload_hex,
        request,
        { roleHeaderProvider: roleHeaders },
      ),
      /approval body has unexpected public fields/u,
    );
    assert.equal(fetched, false);
  }
});

test("retained proof and capsule agree on the signed anchor and leg digests", () => {
  const approval = JSON.parse(readFileSync(
    new URL("../../../fixtures/norito_rpc/atomic_private_settlement_audit_approval_kat_v1.json", import.meta.url),
    "utf8",
  ));
  const { body } = JSON.parse(approval.request_json).approval;
  const vectors = fixture.retained_vectors;
  assert.equal(vectors.network_hex, approval.network_id_hex);
  assert.equal(vectors.payload_hex, approval.requested_payload_digest_hex);
  // Separate fixture runs generate fresh hybrid keys. Only the two retained
  // views share the same policy, statement and delta digests.
  const proof = vectors.proof_response;
  for (const kind of ["proof", "capsule"]) {
    const { statement, delta, manifest } = vectors[`${kind}_response`];
    assert.deepEqual(statement.anchor_root, body.anchor_root);
    assert.deepEqual(delta.anchor_root, body.anchor_root);
    assert.ok(Number.isSafeInteger(statement.anchor_epoch));
    assert.equal(delta.anchor_epoch, statement.anchor_epoch);
    assert.equal(delta.statement_digest, proof.delta.statement_digest);
    assert.deepEqual(manifest, vectors[`${kind}_request`].manifest);
    assert.equal(manifest.legs[body.leg_ordinal].delta_digest, proof.manifest.legs[body.leg_ordinal].delta_digest);
  }
});

for (const [method, operationName, verifierName, kind] of [
  ["getRetainedProof", "RETAINED_PROOF", "privateSettlementVerifyRetainedProofResponseV1", "proof"],
  ["getRetainedCapsule", "RETAINED_CAPSULE", "privateSettlementVerifyRetainedCapsuleResponseV1", "capsule"],
]) {
  const vectors = fixture.retained_vectors;
  const bodyText = JSON.stringify(vectors[`${kind}_request`], null, 2);
  const reply = vectors[`${kind}_response`];
  test(`${method} signs and verifies the exact retained read at the selected validator`, async () => {
    const receipt = jsonBytes(reply);
    const operation = AtomicPrivateSettlementOperationV1[operationName];
    const request = new AtomicPrivateSettlementPreparedRequestV1(operation, bodyText);
    const options = {
      roleHeaderProvider({ method: verb, path, body }) {
        assert.equal(verb, "POST");
        assert.equal(path, operation.path.replace("{payload_digest}", vectors.payload_hex));
        assert.equal(new TextDecoder().decode(body), bodyText);
        return roleHeaders();
      },
    };
    let calls = 0;
    const client = new AtomicPrivateSettlementToriiClientV1("https://committee.example", {
      networkId: vectors.network_hex,
      nativeVerifier: {
        ...acceptingNativeVerifier(),
        [verifierName](received, sent, network, digest) {
          calls += 1;
          assert.deepEqual(received, receipt);
          assert.equal(new TextDecoder().decode(sent), bodyText);
          assert.equal(Buffer.from(network).toString("hex"), vectors.network_hex);
          assert.equal(Buffer.from(digest).toString("hex"), vectors.payload_hex);
        },
      },
      async fetchImpl(target, init) {
        assert.equal(target, `https://committee.example${operation.path.replace("{payload_digest}", vectors.payload_hex)}`);
        assert.equal(init.method, "POST");
        assert.equal(init.headers["Content-Type"], "application/json");
        assert.equal(init.headers["x-iroha-operator-signature"], roleHeaders()["x-iroha-operator-signature"]);
        assert.equal(new TextDecoder().decode(init.body), bodyText);
        return response(receipt, target);
      },
    });
    const result = await client[method](vectors.payload_hex, request, options);
    assert.deepEqual(result.bytes(), receipt);
    assert.equal(calls, 1);
  });

  test(`${method} refuses wrong operations, missing verification and oversized retained data`, async () => {
    const operation = AtomicPrivateSettlementOperationV1[operationName];
    const request = new AtomicPrivateSettlementPreparedRequestV1(operation, bodyText);
    const options = { roleHeaderProvider: roleHeaders };
    assert.throws(
      () => new AtomicPrivateSettlementPreparedRequestV1(operation, new Uint8Array(12 * 1024 * 1024 + 1)),
      /exceeds its route bound/u,
    );
    let fetched = false;
    let verified = false;
    const transport = {
      networkId: vectors.network_hex,
      async fetchImpl(target) {
        fetched = true;
        return response(reply, target);
      },
    };
    const missing = new AtomicPrivateSettlementToriiClientV1("https://committee.example", {
      ...transport,
      nativeVerifier: acceptingNativeVerifier(),
    });
    await assert.rejects(() => missing[method](vectors.payload_hex, auditorCapsuleRequest(), options),
      /bound to another operation/u);
    await assert.rejects(() => missing[method](vectors.payload_hex, request, options),
      /restricted response verifier is unavailable/u);
    assert.equal(fetched, false);
    const nativeVerifier = {
      ...acceptingNativeVerifier(),
      [verifierName]() {
        verified = true;
        throw new Error("private response verification failure");
      },
    };
    const refusing = new AtomicPrivateSettlementToriiClientV1("https://committee.example", {
      ...transport, nativeVerifier,
    });
    await assert.rejects(() => refusing[method](vectors.payload_hex, request, options),
      { message: "atomic private settlement response is invalid" });
    assert.equal(verified, true);
    verified = false;
    const oversized = new AtomicPrivateSettlementToriiClientV1("https://committee.example", {
      ...transport,
      nativeVerifier,
      async fetchImpl(target) {
        return response(reply, target, { headers: { "content-length": String(32 * 1024 * 1024 + 1) } });
      },
    });
    await assert.rejects(() => oversized[method](vectors.payload_hex, request, options),
      AtomicPrivateSettlementToriiErrorV1);
    assert.equal(verified, false);
  });
}

test("the proof string bound applies only to the decoded top-level field", () => {
  const text = '{"pro\\u006ff": "A\\u0051==","nested":{"proof":[256,-1,9007199254740993]}}';
  const parse = (limit) => parseStrictIntegerJsonWithBoundedString(text, "reply", "proof", limit);
  const parsed = parse(4);
  assert.equal(parsed.proof, "AQ==");
  assert.deepEqual(parsed.nested.proof, [256, -1, 9007199254740993n]);
  assert.deepEqual(parsed, parseStrictLosslessIntegerJson(text, "reply"));
  assert.throws(() => parse(3), /exceeds its limit/u);
  assert.throws(() => parse(0), /positive length limit/u);
  const bounded = (raw) => parseStrictIntegerJsonWithBoundedString(raw, "reply", "proof", 4);
  assert.throws(() => bounded('{"proof":[1]}'), /expected a string/u);
  assert.throws(() => bounded('{"proof":"AQ==\\u003d"}'), /exceeds its limit/u);
  // Root object, proof and sibling array already consume three nodes.
  assert.throws(
    () => bounded('{"proof":"AQ==","more":[' + "null,".repeat(1_999_997) + "null]}"),
    /2000000-node limit/u,
  );
});

for (const [method, verifier, reply] of [
  ["getCommitteeProof", "privateSettlementVerifyCommitteeProofResponseV1", fixture.responses.committee_proof],
  ["getRetainedProof", "privateSettlementVerifyRetainedProofResponseV1", fixture.retained_vectors.proof_response],
]) {
  test(method + " admits only bounded canonical base64 before native verification", async () => {
    const { proof, ...metadata } = reply;
    assert.equal(typeof proof, "string");
    assert.equal(proof, fixture.retained_vectors.proof_response.proof);
    const bytes = Buffer.from(proof, "base64");
    assert.equal(bytes.length, 128);
    assert.equal(bytes.toString("base64"), proof);
    const header = JSON.stringify(metadata).slice(0, -1) + ',"proof":';
    const request = new AtomicPrivateSettlementPreparedRequestV1(
      AtomicPrivateSettlementOperationV1.RETAINED_PROOF,
      jsonBytes(fixture.retained_vectors.proof_request),
    );
    let receipt;
    let calls = 0;
    const client = new AtomicPrivateSettlementToriiClientV1("https://committee.example", {
      networkId: fixture.retained_vectors.network_hex,
      nativeVerifier: {
        ...acceptingNativeVerifier(),
        [verifier](received) {
          calls += 1;
          assert.equal(Buffer.compare(received, receipt), 0);
        },
      },
      async fetchImpl(target) {
        return response(receipt, target);
      },
    });
    const read = (tail) => {
      receipt = textEncoder.encode(header + tail + "}");
      const digest = fixture.retained_vectors.payload_hex;
      const options = { roleHeaderProvider: roleHeaders };
      return method === "getRetainedProof"
        ? client.getRetainedProof(digest, request, options)
        : client.getCommitteeProof(digest, options);
    };

    // Standard base64 is checked after JSON string decoding. The verifier
    // and caller still get the original UTF-8 bytes, including escapes.
    for (const valid of ['"AQ=="', '"AQI="', '"AQID"', '"\\u002b\\/8="']) {
      const result = await read(valid);
      assert.equal(Buffer.compare(result.bytes(), receipt), 0);
      result.close();
    }
    for (const malformed of [
      "null", "[]", "[1]", "{}", "[null]", "[[1]]", "[1,]", "[01]", "[-1]", "[-0]",
      "[256]", "[1.0]", "[1e0]", '""', '"AQ"', '"AQ="', '"AQ==="', '"A=Q="',
      '"AB=="', '"AQJ="', '"-_8="', '" AQ=="', '"AQ==\\n"', '"AQ\\u00a0="',
      '"AQ==","pro\\u006ff":"AQ=="', '"AQ==","manifest":{}', '"AQ==","proof_b64":"AQ=="',
    ]) {
      await assert.rejects(read(malformed), AtomicPrivateSettlementToriiErrorV1);
    }
    assert.equal(calls, 4);

    // Three-digit bytes exhausted the 32 MiB JSON envelope as an array.
    // These neighboring byte counts have the same encoded character count.
    const limit = 8 * 1024 * 1024;
    const full = Buffer.alloc(limit, 255).toString("base64");
    const result = await read(JSON.stringify(full));
    assert.ok(receipt.byteLength < 32 * 1024 * 1024);
    assert.equal(Buffer.compare(result.bytes(), receipt), 0);
    result.close();
    const over = Buffer.alloc(limit + 1, 255).toString("base64");
    assert.equal(full.length, over.length);
    await assert.rejects(read(JSON.stringify(over)), AtomicPrivateSettlementToriiErrorV1);
    assert.equal(calls, 5);
    request.close();
  });
}

test("committee proof is network-bound and restricted routes fail closed natively", async () => {
  const committeeProof = fixture.responses.committee_proof;
  const nativeCalls = { committee: [], capsule: [], approval: [] };
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    networkId: attestationNetworkId(),
    nativeVerifier: acceptingNativeVerifier(nativeCalls),
    async fetchImpl(target) {
      return response(committeeProof, target);
    },
  });

  const received = await client.getCommitteeProof(
    fixture.identifiers.payload_hex,
    { roleHeaderProvider: roleHeaders },
  );
  assert.deepEqual(JSON.parse(new TextDecoder().decode(received.bytes())), committeeProof);
  assert.equal(nativeCalls.committee.length, 1);
  assert.deepEqual(
    nativeCalls.committee[0].map((value) => Buffer.from(value).toString("hex")),
    [
      Buffer.from(jsonBytes(committeeProof)).toString("hex"),
      attestationNetworkId().slice(5, 69).toLowerCase(),
      fixture.identifiers.payload_hex,
    ],
  );

  let fetched = false;
  const missing = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    networkId: attestationNetworkId(),
    nativeVerifier: {},
    async fetchImpl() {
      fetched = true;
      throw new Error("must not fetch");
    },
  });
  await assert.rejects(
    () => missing.getCommitteeProof(
      fixture.identifiers.payload_hex,
      { roleHeaderProvider: roleHeaders },
    ),
    /restricted response verifier is unavailable/u,
  );
  assert.equal(fetched, false);

  // A module without the approval-domain export (built before approvals
  // carried the domain), or reporting other bytes, is refused before any fetch.
  for (const domainReport of [
    undefined,
    () => new TextEncoder().encode("iroha:nexus:private-settlement:audit-approval-signature:v0\0"),
  ]) {
    const retiredModule = acceptingNativeVerifier();
    if (domainReport === undefined) {
      delete retiredModule.privateSettlementAuditApprovalSignatureDomainV1;
    } else {
      retiredModule.privateSettlementAuditApprovalSignatureDomainV1 = domainReport;
    }
    const retired = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      networkId: attestationNetworkId(),
      nativeVerifier: retiredModule,
      async fetchImpl() {
        fetched = true;
        throw new Error("must not fetch");
      },
    });
    await assert.rejects(
      () => retired.submitAuditApproval(
        fixture.identifiers.payload_hex,
        auditApprovalRequest(),
        { roleHeaderProvider: roleHeaders },
      ),
      /restricted response verifier is unavailable/u,
    );
    await assert.rejects(
      () => retired.getCommitteeProof(
        fixture.identifiers.payload_hex,
        { roleHeaderProvider: roleHeaders },
      ),
      /restricted response verifier is unavailable/u,
    );
  }
  assert.equal(fetched, false);

  const rejecting = acceptingNativeVerifier();
  rejecting.privateSettlementVerifyAuditorCapsuleResponseWithRequestV1 = () => {
    throw new Error("LEAK_CANARY_NATIVE_RESPONSE");
  };
  const rejected = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    networkId: attestationNetworkId(),
    nativeVerifier: rejecting,
    async fetchImpl(target) {
      return response(fixture.responses.auditor_capsule, target);
    },
  });
  await assert.rejects(
    () => rejected.getAuditorCapsule(
      fixture.identifiers.payload_hex,
      auditorCapsuleRequest(),
      { roleHeaderProvider: roleHeaders },
    ),
    (error) => {
      assert.equal(error.message, "atomic private settlement response is invalid");
      assert.doesNotMatch(String(error), /LEAK_CANARY_NATIVE_RESPONSE/u);
      return true;
    },
  );
});

test("sponsor headers carry one canonical signing key", async () => {
  const { "x-iroha-public-key": _omitted, ...fourHeaders } = sponsorHeaders();
  const longest = Buffer.alloc(8258, 1).toString("base64");
  assert.equal(longest.length, 11012);
  for (const [label, headers, message] of [
    ["missing key", fourHeaders, /unexpected public fields/u],
    ["unpadded base64", { ...fourHeaders, "x-iroha-public-key": "AAAA".repeat(10) + "AA" }, /exact padded standard base64/u],
    ["URL-safe base64", { ...fourHeaders, "x-iroha-public-key": "____".repeat(11) }, /exact padded standard base64/u],
    ["non-canonical padding bits", { ...fourHeaders, "x-iroha-public-key": "AB==" }, /exact padded standard base64/u],
    ["oversized key", { ...fourHeaders, "x-iroha-public-key": Buffer.alloc(8259, 1).toString("base64") }, /exact padded standard base64|1\.\.\.8258 key bytes/u],
  ]) {
    let fetchCalled = false;
    const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
      sponsorHeaderProvider: () => headers,
      async fetchImpl() {
        fetchCalled = true;
        throw new Error("must not run");
      },
    });
    await assert.rejects(() => client.getLegStatus(fixture.identifiers.payload_hex), message, label);
    assert.equal(fetchCalled, false, label);
  }
  const calls = [];
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: () => ({ ...fourHeaders, "X-Iroha-Public-Key": longest }),
    async fetchImpl(target, options) {
      calls.push(options);
      return response(fixture.responses.leg_status, target);
    },
  });
  const result = await client.getLegStatus(fixture.identifiers.payload_hex);
  result.close();
  assert.equal(calls[0].headers["x-iroha-public-key"], longest);
});

test("client rejects header collisions, redirects, substitutions, and extra fields", async () => {
  const prepared = new AtomicPrivateSettlementPreparedRequestV1(
    AtomicPrivateSettlementOperationV1.BUNDLE_SUBMIT,
    '{"transaction":{}}',
  );
  let fetchCalled = false;
  const colliding = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider() {
      return {
        ...sponsorHeaders(),
        "X-Iroha-Account": "substituted",
      };
    },
    async fetchImpl() {
      fetchCalled = true;
      throw new Error("must not run");
    },
  });
  await assert.rejects(() => colliding.submitBundle(prepared), /duplicate header/u);
  assert.equal(fetchCalled, false);

  const redirected = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    async fetchImpl(target) {
      return response(fixture.responses.bundle_status_aborted, target, { redirected: true });
    },
  });
  await assert.rejects(
    () => redirected.getBundleStatus(fixture.identifiers.bundle_hex),
    AtomicPrivateSettlementToriiErrorV1,
  );

  const substituted = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    async fetchImpl(target) {
      return response({
        ...fixture.responses.receipt_pending,
        value: {
          ...fixture.responses.receipt_pending.value,
          bundle_id: fixture.identifiers.payload_json,
        },
      }, target);
    },
  });
  await assert.rejects(
    () => substituted.getBundleReceipt(fixture.identifiers.bundle_hex),
    /response is invalid/u,
  );

  const extraField = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    sponsorHeaderProvider: sponsorHeaders,
    async fetchImpl(target) {
      return response({ ...fixture.responses.leg_status, amount: "canary-secret" }, target);
    },
  });
  await assert.rejects(
    () => extraField.getLegStatus(fixture.identifiers.payload_hex),
    (error) => {
      assert.match(error.message, /response is invalid/u);
      assert.doesNotMatch(error.message, /canary-secret/u);
      return true;
    },
  );
});

test("HTTP failures redact bodies and untrusted reject codes", async () => {
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    async fetchImpl(target) {
      return response(
        { memo: "LEAK_CANARY", amount: 987654 },
        target,
        {
          ok: false,
          status: 400,
          headers: { "x-iroha-reject-code": "memo=LEAK_CANARY_987654" },
        },
      );
    },
  });
  await assert.rejects(
    () => client.getBundleStatus(fixture.identifiers.bundle_hex),
    (error) => {
      assert.match(error.message, /failed with HTTP 400/u);
      assert.doesNotMatch(error.message, /LEAK_CANARY/u);
      assert.doesNotMatch(error.message, /987654/u);
      return true;
    },
  );

  const validCode = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    async fetchImpl(target) {
      return response(
        { memo: "LEAK_CANARY" },
        target,
        {
          ok: false,
          status: 409,
          headers: { "x-iroha-reject-code": "APS_POLICY_DENIED" },
        },
      );
    },
  });
  await assert.rejects(
    () => validCode.getBundleStatus(fixture.identifiers.bundle_hex),
    /reject_code=APS_POLICY_DENIED/u,
  );
});

test("invalid responses discard secret-bearing parser causes", async () => {
  const canary = "LEAK_CANARY_ACCOUNT_AMOUNT";
  const duplicate = textEncoder.encode(`{"${canary}":1,"${canary}":2}`);
  const client = new AtomicPrivateSettlementToriiClientV1("https://torii.example", {
    async fetchImpl(target) {
      return response(duplicate, target);
    },
  });

  await assert.rejects(
    () => client.getBundleStatus(fixture.identifiers.bundle_hex),
    (error) => {
      assert.equal(error.message, "atomic private settlement response is invalid");
      assert.equal(error.cause, undefined);
      assert.doesNotMatch(String(error.stack ?? error), /LEAK_CANARY_ACCOUNT_AMOUNT/u);
      return true;
    },
  );
});
