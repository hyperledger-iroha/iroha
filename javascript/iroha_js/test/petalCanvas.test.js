// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

import assert from "node:assert/strict";
import test from "node:test";
import { PetalFrameCells, drawPetalFrame, petalDrawList } from "../src/petal.js";

test("empty petal and tile paths keep the finder layers in paint order", () => {
  const cells = new PetalFrameCells();
  cells.kanaLight.fill(0);
  const list = petalDrawList(cells);
  const fills = [];
  let circles;
  const context = {
    beginPath() { circles = []; },
    arc(x, y, r) { circles.push({ x, y, r }); },
    fill() { fills.push([this.fillStyle, circles]); },
    save() {}, restore() {}, translate() {}, scale() {}, fillRect() {}, clip() {},
    rect() {}, moveTo() {}, lineTo() {}, stroke() {},
  };
  drawPetalFrame(context, list);
  const { backdrop, light, pink, background } = list.palette;
  const layer = (color, marks = []) => [`rgb(${color.join(", ")})`, marks];
  assert.deepEqual(fills, [
    layer(backdrop), layer(light), layer(pink),
    layer(light, list.finders.flatMap(({ core, petals }) => [core, ...petals])),
    layer(background, list.finders.flatMap((finder) => finder.notches)),
    layer(pink, list.finders.flatMap((finder) => finder.accents)),
    layer(light),
  ]);
});
