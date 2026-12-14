"use strict";

// Consume the unmodified Torii certificates exported after a real four-peer
// idle/Keepalive heartbeat or native key change. This exercises generation handoff and
// never installs a route or manufactures a monetary authorization.

const assert = require("node:assert/strict");
const fs = require("node:fs");
const m = require("./sccp_v1_model.js");
const h = require("./sccp_edr_harness.js");
const { bytes } = require("./sccp_live_fourpeer.js");

// Never perform BigInt coercion on an input string, a boolean or a rounded
// JSON number. The export reader preserves large integers at parse time.
function uint(value) {
  assert(typeof value === "bigint" || Number.isSafeInteger(value), "exact integer required");
  const result = BigInt(value);
  assert(result >= 0n && result <= m.U64_MAX, "u64 required");
  return result;
}

function parseExport(text) {
  return JSON.parse(text, (key, value, context) => {
    if (typeof value !== "number") return value;
    assert(/^[0-9]{1,20}$/.test(context.source), "unsigned integer required");
    return Number.isSafeInteger(value) ? value : uint(BigInt(context.source));
  });
}

function certificate(input, network, keys) {
  assert.deepEqual(input.committee.map((key) => bytes(key, 48, "committee key")), keys);
  const qc = bytes(input.qc, 116, "original QC");
  const header = bytes(input.header, 221, "original X");
  const parsed = m.parseHeader(header);
  assert.equal(parsed.networkId, network);
  assert.equal(parsed.height, uint(input.height));
  assert.equal(parsed.active, true);
  assert.equal(parsed.committeeRoot, m.committeeRoot(keys));
  const signers = m.signerIndices(m.parseQcFixed(qc).signers);
  assert.equal(signers.length, m.quorum(keys.length));
  assert(signers.every((index) => index < keys.length), "signers belong to the original committee");
  const signature = m.bls.G2.Point.fromBytes(
    m.ethers.getBytes(bytes(input.aggregate_signature, 96, "original signature")),
  );
  signature.assertValidity();
  return {
    parsed,
    encoded: [qc, header, m.g2Evm192(signature), m.ethers.concat(keys), m.signerYs(keys, signers)],
  };
}

function decodeBundle(source) {
  assert.equal(source.version, 1);
  assert.equal(typeof source.chain_id, "string");
  assert(source.chain_id.length > 0);
  bytes(source.signed_genesis_wire, null, "original signed genesis");
  assert(!Object.hasOwn(source, "certificate"), "ambiguous certificate sequences");
  assert.equal(source.certificates.length, 3, "normal, rotation, successor certificates");
  const role = source.certificate_roles[1];
  assert(["heartbeat", "key_change"].includes(role), "a named native transition is required");
  assert.deepEqual(source.certificate_roles, ["normal", role, "successor"]);
  const network = bytes(source.network_id, 32, "original network id");
  const instance = bytes(source.consensus_instance, 32, "original consensus instance");
  const initial = source.initial_generation;
  const keys = initial.keys.map((key) => bytes(key, 48, "original generation key"));
  assert.equal(keys.length, 4, "the source run uses four original validators");
  const root = bytes(initial.committee_root, 32, "original committee root");
  assert.equal(m.committeeRoot(keys), root);
  const nextKeys = source.certificates[2].committee.map((key) => bytes(key, 48, "successor key"));
  if (role === "heartbeat") assert.deepEqual(nextKeys, keys, "heartbeat preserves original ordered keys");
  else assert.equal(nextKeys.length, 7, "the native key-change scenario expands four validators to seven");
  const nextRoot = m.committeeRoot(nextKeys);
  if (role === "key_change") assert.notEqual(nextRoot, root, "key change requires a new committee");
  const certificates = source.certificates.map((input, index) => certificate(input, network, index === 2 ? nextKeys : keys));
  const [normal, rotation, successor] = certificates.map((item) => item.parsed);
  assert.equal(normal.rotation, false);
  assert.equal(rotation.rotation, true);
  assert.equal(successor.rotation, false);
  assert.equal(normal.generation, uint(initial.generation));
  assert.equal(rotation.generation, normal.generation, "the outgoing generation signs the rotation");
  assert.equal(rotation.nextCommitteeRoot, nextRoot, "the signed rotation binds the successor's ordered keys");
  assert.equal(successor.generation, rotation.generation + 1n);
  assert(normal.height >= uint(initial.start_height) && uint(initial.start_height) > 0n);
  assert.equal(rotation.height, normal.height + 1n, "the native export includes the immediately preceding block");
  assert.equal(successor.height, rotation.height + 1n);
  assert(rotation.timestampMs > normal.timestampMs);
  assert(successor.timestampMs > rotation.timestampMs);
  const initialDeadline = uint(initial.deadline_ms);
  const startTime = uint(initial.start_timestamp_ms);
  const validity = uint(initial.validity_ms);
  assert.equal(initial.end, null, "the pin must precede generation closure");
  assert(startTime <= normal.timestampMs && validity > 0n && validity <= m.MAX_VALIDITY_MS);
  assert.equal(initialDeadline, startTime + validity > m.U64_MAX ? m.U64_MAX : startTime + validity);
  const renewedDeadline = rotation.timestampMs + rotation.validityMs;
  const successorDeadline = renewedDeadline > m.U64_MAX ? m.U64_MAX : renewedDeadline;
  assert(successorDeadline > initialDeadline, "the actual rotation renews validity");
  // The native producer checks the signed blocks. Cross-check the retained
  // generation records against those exact headers before any local replay.
  assert(Array.isArray(source.generations) && source.generations.length === 2, "ended and successor generations required");
  const [ended, next] = source.generations;
  assert.equal(ended.generation, initial.generation);
  assert.equal(ended.start_height, initial.start_height);
  assert.equal(ended.start_timestamp_ms, initial.start_timestamp_ms);
  assert.equal(ended.validity_ms, initial.validity_ms);
  assert.equal(ended.deadline_ms, initial.deadline_ms);
  assert.deepEqual(ended.keys.map((key) => bytes(key, 48, "ended key")), keys);
  assert.equal(bytes(ended.committee_root, 32, "ended root"), root);
  assert.equal(uint(ended.end.end_height), rotation.height);
  assert.equal(uint(ended.end.end_timestamp_ms), rotation.timestampMs);
  assert.equal(uint(ended.end.successor_validity_ms), rotation.validityMs);
  assert.equal(bytes(ended.end.next_committee_root, 32, "handoff root"), nextRoot);
  assert.deepEqual(next.keys.map((key) => bytes(key, 48, "successor key")), nextKeys);
  assert.equal(bytes(next.committee_root, 32, "successor root"), nextRoot);
  assert.equal(uint(next.generation), successor.generation);
  assert.equal(uint(next.start_height), successor.height);
  assert.equal(uint(next.start_timestamp_ms), rotation.timestampMs);
  assert.equal(uint(next.validity_ms), rotation.validityMs);
  assert.equal(uint(next.deadline_ms), successorDeadline);
  assert.equal(next.end, null);
  if (role === "key_change") {
    assert(!Object.hasOwn(source, "heartbeat"));
    const transition = source.transition;
    assert.equal(uint(transition.boundary_height), rotation.height);
    assert.equal(uint(transition.successor_height), successor.height);
    assert.deepEqual(transition.ordered_old_committee.map((key) => bytes(key, 48, "old key")), keys);
    assert.deepEqual(transition.ordered_new_committee.map((key) => bytes(key, 48, "new key")), nextKeys);
    bytes(transition.original_boundary_wire, null, "original boundary block");
    bytes(transition.original_successor_wire, null, "original successor block");
  } else {
    assert(!Object.hasOwn(source, "transition"));
    assert.equal(uint(source.heartbeat.height), rotation.height);
    bytes(source.heartbeat.signed_block_wire, null, "original heartbeat block");
  }
  for (const [index, item] of certificates.entries()) {
    assert(((item.parsed.timestampMs + 999n) / 1000n) * 1000n <= (index < 2 ? initialDeadline : successorDeadline), "generation remains live at replay time");
  }
  const deployment = {
    tairaNetworkId: network, consensusInstance: instance,
    networkTag: m.PROFILES.ethereum.tag, routeRevision: 1,
    maxWrappedSupply: 1_000_000_000_000_000_000n,
    initialGeneration: normal.generation, initialCommitteeRoot: root,
    initialStartHeight: uint(initial.start_height), initialUntilMs: initialDeadline,
  };
  if (role === "heartbeat") assert(Object.hasOwn(source, "destination_latch"), "heartbeat export requires explicit destination latch certificate");
  let latch = null;
  if (Object.hasOwn(source, "destination_latch")) {
    const input = source.destination_latch;
    assert.equal(role, "heartbeat", "native V1 latch export requires unchanged heartbeat keys");
    assert.equal(input.version, 1);
    assert.equal(input.provenance, "runtime_test_quorum_not_chain_output");
    assert.equal(input.rule, "V1");
    latch = certificate(input.certificate, network, keys);
    assert.equal(latch.encoded[0], certificates[0].encoded[0], "malicious test certificate retains original QC and signers");
    assert.equal(latch.encoded[1], m.encodeHeader({ ...normal, timestampMs: normal.timestampMs + 1n }), "only the deliberately conflicting timestamp changes");
    assert(latch.parsed.timestampMs < rotation.timestampMs, "conflict precedes the authentic handoff");
    assert(((latch.parsed.timestampMs + 999n) / 1000n) * 1000n <= initialDeadline, "conflict replay remains within original deadline");
    assert.notEqual(m.checkpointId(latch.encoded[1]), m.checkpointId(certificates[0].encoded[1]));
  }
  return { role, certificates, normal, successor, initial, root, nextRoot, initialDeadline, successorDeadline, deployment, latch };
}

/** Replay the explicit malicious native-key test certificate on its own fresh deployment. */
async function replayLatch(hardfork, bundle) {
  const { certificates, normal, deployment, latch } = bundle;
  assert(latch, "a labeled native-key conflict is required");
  const chain = await h.Chain.open(m.PROFILES.ethereum, { hardfork, allowBlocksWithSameTimestamp: true });
  try {
    assert.equal(BigInt(await chain.rpc("eth_chainId", [])), 1n);
    const at = (latch.parsed.timestampMs + 999n) / 1000n;
    const { destination, address } = await h.deploy(chain, deployment, { at });
    assert.equal(address, m.create2Address(h.initCode(deployment)));
    assert.equal(await chain.rpc("eth_getCode", [address, "latest"]), h.expectedRuntime(h.immutableWords(deployment)));
    await destination.tx("submitCheckpoints", [[certificates[0].encoded]], { at });
    const originalId = m.checkpointId(certificates[0].encoded[1]);
    const conflictingId = m.checkpointId(latch.encoded[1]);
    assert.equal(await destination.view("checkpointHeader", [normal.height]), originalId);
    const state = Array.from(await destination.view("committeeState"));
    const pause = Array.from(await destination.view("pauseState"));
    assert.equal(await destination.view("equivocated"), false);
    const badQc = m.ethers.getBytes(latch.encoded[0]); badQc[80] ^= 1;
    await h.expectRevert(destination.tx("submitCheckpoints", [[[m.ethers.hexlify(badQc), ...latch.encoded.slice(1)]]], { at }), "BadSignature");
    assert.deepEqual(Array.from(await destination.view("committeeState")), state);
    assert.equal(await destination.view("equivocated"), false);
    assert.equal(await destination.view("checkpointHeader", [normal.height]), originalId);
    const receipt = await destination.tx("submitCheckpoints", [[latch.encoded]], { at });
    assert.equal(destination.logs(receipt).length, 2);
    assert.deepEqual(destination.events(receipt).map((event) => event.parsed.name), ["SccpCertificate", "SccpLatched"]);
    const published = destination.events(receipt, "SccpCertificate");
    assert.equal(published.length, 1);
    assert.deepEqual(Array.from(published[0].parsed.args), [normal.height, normal.generation, ...latch.encoded.slice(0, 3)]);
    const latched = destination.events(receipt, "SccpLatched");
    assert.equal(latched.length, 1);
    assert.deepEqual(Array.from(latched[0].parsed.args), [1n, normal.generation, normal.height, originalId, conflictingId]);
    assert.equal(destination.events(receipt, "SccpCheckpointed").length, 0);
    assert.equal(destination.events(receipt, "SccpCommitteeRotated").length, 0);
    const frozen = [...state]; frozen[1] = 0n;
    assert.deepEqual(Array.from(await destination.view("committeeState")), frozen);
    assert.equal(await destination.view("equivocated"), true);
    assert.equal(await destination.view("checkpointHeader", [normal.height]), originalId);
    await h.expectRevert(destination.tx("submitCheckpoints", [[certificates[1].encoded]], { at }), "Equivocated");
    assert.deepEqual(Array.from(await destination.view("committeeState")), frozen);
    assert.equal(await destination.view("checkpointHeader", [certificates[1].parsed.height]), m.ZERO32);
    assert.deepEqual(Array.from(await destination.view("pauseState")), pause);
    assert.equal(await destination.view("totalSupply"), 0n);
    assert.equal(await destination.view("opCount"), 0n);
    assert.equal(await destination.view("equivocated"), true);
    return { provenance: "runtime_test_quorum_not_chain_output", rule: "V1", address, height: normal.height.toString(), generation: normal.generation.toString(), original_checkpoint: originalId, conflicting_checkpoint: conflictingId, until_ms: "0", latched: true, later_checkpoint_refusal: "Equivocated", monetary_effects: 0, gas_used: BigInt(receipt.gasUsed).toString() };
  } finally {
    await chain.close();
  }
}

// One fresh certificate per transaction. Comparing the complete raw log list
// also rejects interposed or unknown logs, which a per-event filter would hide.
function verifyCheckpointLogs(logs, { parsed, encoded }, successorDeadline) {
  const expected = [
    m.eventLog("SccpCertificate", [parsed.height, parsed.generation, ...encoded.slice(0, 3)]),
    m.eventLog("SccpCheckpointed", [parsed.height, m.checkpointId(encoded[1])]),
  ];
  if (parsed.rotation) {
    expected.push(m.eventLog("SccpCommitteeRotated", [
      parsed.generation + 1n, parsed.nextCommitteeRoot, successorDeadline, parsed.height + 1n,
    ]));
  }
  assert.deepEqual(logs, expected, "receipt must match the ordered original handoff");
}

async function replay(file) {
  const raw = fs.readFileSync(file);
  const source = parseExport(raw.toString("utf8"));
  const bundle = decodeBundle(source);
  const { role, certificates, normal, successor, initial, root, nextRoot, initialDeadline, successorDeadline, deployment } = bundle;
  const results = [];
  for (const hardfork of ["prague", "osaka"]) {
    const chain = await h.Chain.open(m.PROFILES.ethereum, { hardfork, allowBlocksWithSameTimestamp: true });
    try {
      assert.equal(BigInt(await chain.rpc("eth_chainId", [])), 1n);
      const { destination, address } = await h.deploy(chain, deployment, {
        at: (normal.timestampMs + 999n) / 1000n,
      });
      assert.equal(address, m.create2Address(h.initCode(deployment)));
      assert.equal(await chain.rpc("eth_getCode", [address, "latest"]), h.expectedRuntime(h.immutableWords(deployment)));
      const steps = [];
      for (const [index, item] of certificates.entries()) {
        const { parsed, encoded } = item;
        const at = (parsed.timestampMs + 999n) / 1000n;
        const forgedQc = m.ethers.getBytes(encoded[0]);
        forgedQc[80] ^= 1;
        await h.expectRevert(destination.tx("submitCheckpoints", [[[m.ethers.hexlify(forgedQc), ...encoded.slice(1)]]], { at }), "BadSignature");
        const foreign = [...encoded];
        const foreignHeader = m.ethers.getBytes(encoded[1]);
        foreignHeader[16] ^= 1;
        foreign[1] = m.ethers.hexlify(foreignHeader);
        await h.expectRevert(destination.tx("submitCheckpoints", [[foreign]], { at }), "BadHeader");
        assert.equal(await destination.view("checkpointHeader", [parsed.height]), m.ZERO32);
        const receipt = await destination.tx("submitCheckpoints", [[encoded]], { at });
        assert.equal(await destination.view("checkpointHeader", [parsed.height]), m.checkpointId(encoded[1]));
        verifyCheckpointLogs(destination.logs(receipt), item, successorDeadline);
        const [currentRoot, untilMs, start, high, generation] = await destination.view("committeeState");
        assert.equal(currentRoot, index === 0 ? root : nextRoot);
        assert.equal(high, parsed.height);
        assert.equal(generation, index === 0 ? normal.generation : successor.generation);
        assert.equal(start, index === 0 ? BigInt(initial.start_height) : successor.height);
        assert.equal(untilMs, index === 0 ? initialDeadline : successorDeadline);
        const duplicateError = index === 1 ? "CommitteeNotAccepted" : "NothingToDo";
        await h.expectRevert(destination.tx("submitCheckpoints", [[encoded]], { at }), duplicateError);
        assert.equal(await destination.view("totalSupply"), 0n);
        assert.equal(await destination.view("opCount"), 0n);
        steps.push({ height: parsed.height.toString(), generation: parsed.generation.toString(), rotation: parsed.rotation, checkpoint: m.checkpointId(encoded[1]), gas_used: BigInt(receipt.gasUsed).toString(), duplicate_refusal: duplicateError });
      }
      const at = (successor.timestampMs + 999n) / 1000n;
      await h.expectRevert(destination.tx("submitCheckpoints", [[certificates[0].encoded]], { at }), "CommitteeNotAccepted");
      await h.expectRevert(destination.tx("submitCheckpoints", [[certificates[2].encoded]], { at: successorDeadline / 1000n + 1n }), "CommitteeNotAccepted");
      assert.equal(await destination.view("totalSupply"), 0n);
      assert.equal(await destination.view("opCount"), 0n);
      assert.equal(await destination.view("equivocated"), false);
      results.push({ hardfork, chain_id: 1, address, steps, successor_deadline_ms: successorDeadline.toString(), old_generation_refused: true, expired_successor_refused: true, monetary_effects: 0, destination_latch: bundle.latch ? await replayLatch(hardfork, bundle) : null });
    } finally {
      await chain.close();
    }
  }
  return { scope: `actual native ${role} and successor certificates to local chain-1 CREATE2 checkpoints; no route or monetary authority`, source_sha256: m.sha256(raw), source_chain_id: source.chain_id, results };
}

if (require.main === module) {
  assert.equal(process.argv.length, 3, "pass the actual native heartbeat or key-change export");
  replay(process.argv[2]).then((result) => process.stdout.write(`${JSON.stringify(result, null, 2)}\n`)).catch((error) => {
    process.stderr.write(`${error.stack}\n`);
    process.exitCode = 1;
  });
}

module.exports = { certificate, decodeBundle, parseExport, verifyCheckpointLogs, replayLatch, replay };
