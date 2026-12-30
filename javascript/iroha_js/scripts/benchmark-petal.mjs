#!/usr/bin/env node
// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

// Run with Node. An optional second SDK directory interleaves baseline
// measurements with the working tree to limit drift from machine load.
import assert from "node:assert/strict";
import { resolve } from "node:path";
import { performance } from "node:perf_hooks";
import { pathToFileURL } from "node:url";
import * as current from "../src/petal.js";

function payload(length) {
  const random = new current.PetalXorshift32(2);
  return Uint8Array.from({ length }, () => random.nextByte());
}

const data = payload(12182);
const large = payload(65536);
const encoder = new current.PetalStreamEncoder(data, 2);
const captures = Array.from({ length: 8 }, (_, i) =>
  current.PetalLuma.fromImageData(current.renderPetalFrame(encoder.cells(i), { size: 512, supersample: 2 })),
);

function workloads(sdk) {
  const normal = new sdk.PetalStreamEncoder(data, 2);
  const full = new sdk.PetalStreamEncoder(large, 2);
  const cells = captures.map((_, i) => normal.cells(i));
  const images = captures.map(({ width, height, data: pixels }) => new sdk.PetalLuma(width, height, pixels));
  // Begin beyond the systematic pass to exercise a dense repair-only solve.
  const packets = Array.from({ length: 42 }, (_, i) =>
    normal.laneData(1000 + i).fields.map((bytes, sector) => sdk.parseAtomLane(sdk.fieldLane(sector), bytes)),
  ).flat();
  const recover = () => {
    const receiver = new sdk.PetalStreamAssembler();
    for (const packet of packets) receiver.pushAtoms(packet);
    return receiver.takeCompleted();
  };
  assert.deepEqual(recover()?.payload, data);
  const scan = () => {
    // Use a fixed work model so a faster scanner does the same work.
    const session = new sdk.PetalScanSession(undefined, () => 0);
    images.forEach((image, i) => session.push(image, i * 50));
    return session.stats();
  };
  const stats = scan();
  assert.equal(stats.readable, images.length);
  assert.ok(stats.kanaLanes > 0 && stats.turnLanes > 0);
  return {
    "Encode 12,182 B": [100, (i) => normal.cells(1000 + i)],
    "Encode 65,536 B": [20, (i) => full.cells(1000 + i)],
    "Vector draw list": [200, (i) => sdk.petalDrawList(cells[i % cells.length])],
    "Render 512 px 2x": [1, (i) => sdk.renderPetalFrame(cells[i % cells.length], { size: 512, supersample: 2 })],
    "Scan 8 captures": [1, scan],
    "Recover 12,182 B": [10, recover],
  };
}

const suites = [workloads(current)];
if (process.argv[2]) {
  const baseline = await import(pathToFileURL(resolve(process.argv[2], "src/petal.js")).href);
  suites.unshift(workloads(baseline));
}
console.log("Median elapsed milliseconds per operation", suites.length === 2 ? "(baseline, current)" : "(current)");
for (const name of Object.keys(suites[0])) {
  const samples = suites.map(() => []);
  for (let round = 0; round < 9; round += 1) {
    for (let j = 0; j < suites.length; j += 1) {
      const index = (round + j) % suites.length;
      const [iterations, run] = suites[index][name];
      const start = performance.now();
      for (let i = 0; i < iterations; i += 1) run(round * iterations + i);
      const elapsed = performance.now() - start;
      if (round >= 2) samples[index].push(elapsed / iterations);
    }
  }
  console.log(name.padEnd(20), ...samples.map((times) => times.sort((a, b) => a - b)[3].toFixed(3)));
}
