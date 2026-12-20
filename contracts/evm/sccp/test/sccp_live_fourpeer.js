"use strict";

// Replay the public output of integration_tests/tests/sccp_lanes/main.rs on
// the actual locked CREATE2 destination. The input is emitted only after all
// four real peers verify the original native certificate and the launch gate.
// This qualifies native checkpoint interoperability; it does not install a route.
// Run after the four-peer test:
// node contracts/evm/sccp/test/sccp_live_fourpeer.js target/sccp-continuation/live-fourpeer-sccp.json

const assert = require("node:assert/strict");
const fs = require("node:fs");
const m = require("./sccp_v1_model.js");
const h = require("./sccp_edr_harness.js");
const { decodePin, parseExport, verifyCheckpointLogs } = require("./sccp_live_heartbeat.js");

function decodeCheckpoint(source) {
  for (const field of ["certificates", "certificate_roles", "generations", "transition", "heartbeat", "idle", "destination_latch"]) {
    assert(!Object.hasOwn(source, field), "a standalone checkpoint cannot discard handoff history");
  }
  return decodePin(source, source.certificate);
}

async function replay(file) {
  const raw = fs.readFileSync(file);
  const source = parseExport(raw.toString("utf8"));
  const { first, deployment } = decodeCheckpoint(source);
  const { parsed, encoded: certificate } = first;
  const [qc, header] = certificate;
  const at = (parsed.timestampMs + 999n) / 1000n;
  const results = [];
  for (const hardfork of ["prague", "osaka"]) {
    const chain = await h.Chain.open(m.PROFILES.ethereum, { hardfork, allowBlocksWithSameTimestamp: true });
    try {
      assert.equal(BigInt(await chain.rpc("eth_chainId", [])), 1n);
      const { destination, address } = await h.deploy(chain, deployment, { at });
      assert.equal(address, m.create2Address(h.initCode(deployment)));
      assert.equal(await chain.rpc("eth_getCode", [address, "latest"]), h.expectedRuntime(h.immutableWords(deployment)));
      const forged = m.ethers.getBytes(qc);
      forged[80] ^= 1;
      await h.expectRevert(destination.tx("submitCheckpoints", [[[m.ethers.hexlify(forged), ...certificate.slice(1)]]], { at }), "BadSignature");
      const foreignHeader = m.ethers.getBytes(header);
      foreignHeader[16] ^= 1;
      const foreign = [...certificate];
      foreign[1] = m.ethers.hexlify(foreignHeader);
      await h.expectRevert(destination.tx("submitCheckpoints", [[foreign]], { at }), "BadHeader");
      assert.equal(await destination.view("checkpointHeader", [parsed.height]), m.ZERO32);
      const receipt = await destination.tx("submitCheckpoints", [[certificate]], { at });
      assert.equal(await destination.view("checkpointHeader", [parsed.height]), m.checkpointId(header));
      verifyCheckpointLogs(destination.logs(receipt), first);
      assert.equal((await destination.view("committeeState"))[3], parsed.height);
      // A duplicate carries no progress and is rejected without changing the stored result.
      await h.expectRevert(destination.tx("submitCheckpoints", [[certificate]], { at }), "NothingToDo");
      assert.equal(await destination.view("totalSupply"), 0n);
      assert.equal(await destination.view("opCount"), 0n);
      assert.equal(await destination.view("checkpointHeader", [parsed.height]), m.checkpointId(header));
      const expiredAt = deployment.initialUntilMs / 1000n + 1n;
      await h.expectRevert(destination.tx("submitCheckpoints", [[certificate]], { at: expiredAt }), "CommitteeNotAccepted");
      assert.equal(await destination.view("checkpointHeader", [parsed.height]), m.checkpointId(header));
      assert.equal(await destination.view("totalSupply"), 0n);
      assert.equal(await destination.view("opCount"), 0n);
      results.push({ hardfork, chain_id: 1, address, height: parsed.height.toString(), checkpoint: m.checkpointId(header), gas_used: BigInt(receipt.gasUsed).toString(), rejections: ["BadSignature", "BadHeader", "NothingToDo", "CommitteeNotAccepted"] });
    } finally {
      await chain.close();
    }
  }
  return { scope: "real-four-peer certificate to chain-1 CREATE2 checkpoint; route activation remains closed by Parliament", source_sha256: m.sha256(raw), source_chain_id: source.chain_id, results };
}

if (require.main === module) {
  assert.equal(process.argv.length, 3, "pass the actual four-peer public export path");
  replay(process.argv[2]).then((result) => process.stdout.write(`${JSON.stringify(result, null, 2)}\n`)).catch((error) => {
    process.stderr.write(`${error.stack}\n`);
    process.exitCode = 1;
  });
}

module.exports = { decodeCheckpoint, replay };
