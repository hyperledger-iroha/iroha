"use strict";

// Structural replay-adapter tests use public fixtures and unsigned header edits.
// They do not claim native-network or signature qualification of those edits.
const { test } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const m = require("./sccp_v1_model.js");
const { bytes, certificate, decodeBundle, parseExport, verifyCheckpointLogs } = require("./sccp_live_heartbeat.js");
const { decodeCheckpoint, replay } = require("./sccp_live_fourpeer.js");
const vectors = require("../../../../fixtures/sccp/finality_v1.json");

function row(label) {
  const source = vectors.certificates.find((item) => item.label === label);
  const keys = source.evm.committee.slice(2).match(/.{96}/g).map((key) => `0x${key}`);
  return { source, keys, certificate: { height: source.header_fields.height, committee: keys,
    qc: source.evm.qc, header: source.evm.header, aggregate_signature: source.aggregate_signature.compressed } };
}

function sequence(role) {
  const old = row("n4_lowest_q");
  const next = role === "heartbeat" ? old : row("n7_lowest_q");
  const normal = m.parseHeader(old.certificate.header);
  const rotation = { ...normal, height: normal.height + 1n, timestampMs: normal.timestampMs + 3_600_000n,
    flags: m.FLAG_ACTIVE | m.FLAG_ROTATION, nextCommitteeRoot: m.committeeRoot(next.keys), validityMs: 1_209_600_000n };
  const successor = { ...normal, height: normal.height + 2n, timestampMs: rotation.timestampMs + 1_000n,
    generation: normal.generation + 1n, committeeRoot: m.committeeRoot(next.keys) };
  const result = { version: 1, chain_id: "structural-test-only", signed_genesis_wire: [1],
    // Global instance for this synthetic scope. Its raw Blake2b digest ends in 00.
    network_id: normal.networkId, consensus_instance: "0x5a3baf2f085f10bc775a6e51de4e18260c12edb284e7f28a6ebc1b9190b22701",
    initial_generation: { ...old.source.pin, deadline_ms: old.source.pin.until_ms, keys: old.keys,
      cause: { cause: "heartbeat", detail: null },
      start_timestamp_ms: old.source.pin.until_ms - 1_209_600_000, validity_ms: 1_209_600_000, end: null },
    certificate_roles: ["normal", role, "successor"], certificates: [old.certificate,
      { ...old.certificate, height: Number(rotation.height), header: m.encodeHeader(rotation) },
      { ...next.certificate, height: Number(successor.height), header: m.encodeHeader(successor) }] };
  const boundary = Number(rotation.height), start = Number(successor.height);
  result.generations = [
    { ...result.initial_generation, end: { end_height: boundary, end_timestamp_ms: Number(rotation.timestampMs),
      next_committee_root: rotation.nextCommitteeRoot, successor_validity_ms: Number(rotation.validityMs) } },
    { keys: next.keys, committee_root: successor.committeeRoot, generation: Number(successor.generation),
      cause: { cause: role, detail: null },
      start_height: start, start_timestamp_ms: Number(rotation.timestampMs), validity_ms: Number(rotation.validityMs),
      deadline_ms: Number(rotation.timestampMs + rotation.validityMs), end: null },
  ];
  if (role === "key_change") result.transition = {
    boundary_height: boundary, successor_height: start, ordered_old_committee: old.keys, ordered_new_committee: next.keys,
    original_boundary_wire: [1], original_successor_wire: [2],
  };
  if (role === "heartbeat") result.heartbeat = { height: boundary, signed_block_wire: [1] };
  if (role === "heartbeat") result.destination_latch = { version: 1, provenance: "runtime_test_quorum_not_chain_output", rule: "V1", certificate: {
    ...old.certificate, header: m.encodeHeader({ ...normal, timestampMs: normal.timestampMs + 1n }),
  } };
  return result;
}

test("certificate adapter retains original QC, header and compressed-signature point", () => {
  const input = row("n4_lowest_q");
  const decoded = certificate(input.certificate, input.source.header_fields.network_id, input.keys);
  assert.equal(decoded.encoded[0], input.certificate.qc);
  assert.equal(decoded.encoded[1], input.certificate.header);
  assert.equal(decoded.encoded[2], input.source.evm.signature);
});

test("handoff input preserves exact u64 values and rejects rounded coordinates", () => {
  assert.equal(parseExport('{"height":18446744073709551615}').height, m.U64_MAX);
  for (const number of ["18446744073709551616", "1e2", "1.0", "-1"]) {
    assert.throws(() => parseExport(`{"height":${number}}`));
  }
  assert.equal(decodeBundle(parseExport(JSON.stringify(sequence("heartbeat")))).role, "heartbeat");
  const unsafe = sequence("key_change");
  unsafe.initial_generation.generation = Number.MAX_SAFE_INTEGER + 1;
  assert.throws(() => decodeBundle(unsafe), /exact integer/);
});

test("signed block markers must be nonempty bytes", () => {
  for (const wire of [[1], "0x00ff"]) bytes(wire, null, "signed block");
  for (const wire of [[], [true], [-1], [256], "0x", "abc", "zz", { length: 1 }]) {
    assert.throws(() => bytes(wire, null, "signed block"));
  }
});

test("standalone replay rejects incomplete pins, conflicting transitions and inexact coordinates", async (t) => {
  const source = sequence("heartbeat");
  const ordinary = {
    version: source.version, chain_id: source.chain_id, signed_genesis_wire: source.signed_genesis_wire,
    network_id: source.network_id, consensus_instance: source.consensus_instance,
    initial_generation: source.initial_generation, certificate: source.certificates[0],
  };
  assert.deepEqual(decodeCheckpoint(ordinary).deployment, decodeBundle(source).deployment);
  assert.throws(() => decodeCheckpoint({ ...ordinary, chain_id: "another-chain" }), /consensus instance/);
  for (const field of ["certificates", "certificate_roles", "generations", "heartbeat", "idle", "transition", "destination_latch"]) {
    assert.throws(() => decodeCheckpoint({ ...ordinary, [field]: null }), /discard handoff history/);
  }
  for (const field of ["validity_ms", "start_timestamp_ms", "deadline_ms", "cause", "end"]) {
    const input = structuredClone(ordinary);
    if (["cause", "end"].includes(field)) delete input.initial_generation[field];
    else input.initial_generation[field]++;
    assert.throws(() => decodeCheckpoint(input));
  }
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "sccp-checkpoint-"));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const file = path.join(directory, "ambiguous.json");
  fs.writeFileSync(file, JSON.stringify({ ...ordinary, generations: source.generations }));
  await assert.rejects(replay(file), /discard handoff history/);
  fs.writeFileSync(file, JSON.stringify(ordinary).replace(/"height":\d+/, "$&.0"));
  await assert.rejects(replay(file), /unsigned integer required/);
});

for (const role of ["heartbeat", "key_change"]) {
  test(`accepts the original committees of a structurally valid ${role}`, () => {
    const decoded = decodeBundle(sequence(role));
    assert.equal(decoded.role, role);
    assert.equal(decoded.successor.generation, decoded.normal.generation + 1n);
    assert.equal(decoded.root === decoded.nextRoot, role === "heartbeat");
  });
  test(`rejects changed initial generation times and ambiguous ${role} source data`, () => {
    for (const mutate of [
      (input) => { input.generations[0].start_timestamp_ms += 1; },
      (input) => { input.chain_id += "-different"; },
      (input) => { input.consensus_instance = vectors.verification_context.consensus_instance; },
      (input) => { input.initial_generation.end = input.generations[0].end; },
      (input) => { input.initial_generation.validity_ms++; input.generations[0].validity_ms++; },
      (input) => { input.initial_generation.deadline_ms++; input.generations[0].deadline_ms++; },
      (input) => { input.generations[1].start_height = String(input.generations[1].start_height); },
      (input) => { input.signed_genesis_wire = [false]; },
      (input) => { if (input.transition) input.heartbeat = {}; else input.transition = {}; },
      (input) => { if (input.transition) input.transition.original_boundary_wire = [256]; else input.heartbeat.signed_block_wire = "zz"; },
    ]) {
      const input = sequence(role);
      mutate(input);
      assert.throws(() => decodeBundle(input));
    }
  });
  test(`rejects incomplete or conflicting ${role} generation records`, () => {
    for (const mutate of [
      (input) => { delete input.generations; },
      (input) => { input.certificates = { ...input.certificates, length: 3 }; },
      (input) => input.generations.reverse(),
      (input) => { input.generations[0].end.end_height -= 1; },
      (input) => { input.generations[0].end.next_committee_root = m.ZERO32; },
      (input) => { input.generations[0].cause = { cause: "resync", detail: null }; },
      (input) => { input.generations[1].cause = { cause: "resync", detail: null }; },
      (input) => { delete input.generations[1].cause; },
      (input) => { input.generations[1].deadline_ms += 1; },
      (input) => { input.generations[1].end = input.generations[0].end; },
      (input) => { input.certificate = input.certificates[0]; },
      (input) => { if (input.transition) input.transition.original_successor_wire = []; else input.heartbeat.height--; },
    ]) {
      const input = sequence(role);
      mutate(input);
      assert.throws(() => decodeBundle(input));
    }
  });
}

test("native handoff replay requires the original checkpoint immediately before rotation", () => {
  const { certificates, successor, nextRoot, successorDeadline } = decodeBundle(sequence("key_change"));
  const [normal, rotation] = certificates;
  const published = ({ parsed, encoded }) => m.eventLog("SccpCertificate", [parsed.height, parsed.generation, ...encoded.slice(0, 3)]);
  const stored = ({ parsed, encoded }) => m.eventLog("SccpCheckpointed", [parsed.height, m.checkpointId(encoded[1])]);
  const cert = published(rotation), checkpoint = stored(rotation);
  const rotated = m.eventLog("SccpCommitteeRotated", [successor.generation, nextRoot, successorDeadline, successor.height]);
  verifyCheckpointLogs([published(normal), stored(normal)], normal, successorDeadline);
  verifyCheckpointLogs([cert, checkpoint, rotated], rotation, successorDeadline);
  for (const logs of [
    [cert, rotated], [cert, checkpoint], [cert, rotated, checkpoint],
    [cert, checkpoint, stored(normal), rotated], [cert, stored(normal), rotated],
    [cert, { ...checkpoint, data: m.ZERO32 }, rotated],
    [cert, checkpoint, m.eventLog("SccpCommitteeRotated", [successor.generation, nextRoot, successorDeadline - 1n, successor.height])],
  ]) {
    assert.throws(() => verifyCheckpointLogs(logs, rotation, successorDeadline), /ordered original handoff/);
  }
});

test("refuses role substitution", () => {
  const input = sequence("heartbeat"); input.certificate_roles[1] = "key_change";
  assert.throws(() => decodeBundle(input));
  assert.throws(() => decodeBundle({ ...sequence("key_change"), idle: {} }));
});
test("refuses successor committee order substitution", () => {
  const input = sequence("key_change"); input.certificates[2].committee.reverse();
  assert.throws(() => decodeBundle(input));
});
test("refuses outgoing committee substitution", () => {
  const input = sequence("key_change"); input.certificates[1].committee = input.certificates[2].committee;
  assert.throws(() => decodeBundle(input));
});
test("refuses a successor header outside the signed next root", () => {
  const input = sequence("key_change");
  const parsed = m.parseHeader(input.certificates[1].header);
  input.certificates[1].header = m.encodeHeader({ ...parsed, nextCommitteeRoot: parsed.committeeRoot });
  assert.throws(() => decodeBundle(input));
});
test("refuses generation expiry before replay", () => {
  const input = sequence("heartbeat"); input.initial_generation.deadline_ms = 1;
  assert.throws(() => decodeBundle(input));
});
test("refuses duplicate or unnamed sequence roles", () => {
  const input = sequence("heartbeat"); input.certificate_roles[2] = "normal";
  assert.throws(() => decodeBundle(input));
});
test("refuses quorum bits outside the original committee", () => {
  const input = row("n4_lowest_q");
  const qc = m.ethers.getBytes(input.certificate.qc); qc.fill(0, 112); qc[115] = 0x43;
  assert.throws(() => certificate({ ...input.certificate, qc: Array.from(qc) }, input.source.header_fields.network_id, input.keys));
});

function latchSequence() {
  const input = sequence("heartbeat");
  const normal = input.certificates[0];
  const x = m.parseHeader(normal.header);
  input.destination_latch = { version: 1, provenance: "runtime_test_quorum_not_chain_output", rule: "V1", certificate: {
    ...normal, header: m.encodeHeader({ ...x, timestampMs: x.timestampMs + 1n }),
  } };
  return input;
}

test("latch decoder retains original certificates and explicitly malicious bytes without signing", () => {
  const input = latchSequence();
  const before = JSON.stringify(input);
  const decoded = decodeBundle(input);
  assert.equal(JSON.stringify(input), before);
  assert.equal(decoded.latch.encoded[0], input.destination_latch.certificate.qc);
  assert.equal(decoded.latch.encoded[1], input.destination_latch.certificate.header);
  assert.equal(decoded.latch.encoded[2], decoded.certificates[0].encoded[2]);
  assert.equal(decoded.latch.parsed.timestampMs, decoded.normal.timestampMs + 1n);
  assert.notEqual(m.checkpointId(decoded.latch.encoded[1]), m.checkpointId(decoded.certificates[0].encoded[1]));
});

for (const [name, change] of [
  ["version alias", (input) => { input.destination_latch.version = true; }],
  ["chain-output provenance", (input) => { input.destination_latch.provenance = "chain_output"; }],
  ["different rule", (input) => { input.destination_latch.rule = "V2"; }],
  ["missing certificate", (input) => { delete input.destination_latch.certificate; }],
  ["substituted committee", (input) => { input.destination_latch.certificate.committee = [...input.certificates[0].committee].reverse(); }],
  ["changed original QC", (input) => { const qc = m.ethers.getBytes(input.certificates[0].qc); qc[80] ^= 1; input.destination_latch.certificate.qc = m.ethers.hexlify(qc); }],
  ["unchanged X", (input) => { input.destination_latch.certificate.header = input.certificates[0].header; }],
  ["changed generation", (input) => { const x = m.parseHeader(input.destination_latch.certificate.header); input.destination_latch.certificate.header = m.encodeHeader({ ...x, generation: x.generation + 1n }); }],
  ["wrong timestamp delta", (input) => { const x = m.parseHeader(input.destination_latch.certificate.header); input.destination_latch.certificate.header = m.encodeHeader({ ...x, timestampMs: x.timestampMs + 1n }); }],
  ["timestamp after heartbeat", (input) => { const x = m.parseHeader(input.certificates[1].header); input.certificates[1].header = m.encodeHeader({ ...x, timestampMs: m.parseHeader(input.certificates[0].header).timestampMs + 1n }); }],
]) {
  test(`latch decoder refuses ${name}`, () => {
    const input = latchSequence(); change(input);
    assert.throws(() => decodeBundle(input));
  });
}

test("latch decoder refuses key-change substitution", () => {
  const input = sequence("key_change");
  input.destination_latch = latchSequence().destination_latch;
  assert.throws(() => decodeBundle(input));
});

test("heartbeat export requires the labeled malicious test certificate", () => {
  const input = sequence("heartbeat"); delete input.destination_latch;
  assert.throws(() => decodeBundle(input), /heartbeat export requires/);
});
