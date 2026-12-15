import assert from "node:assert/strict";
import test from "node:test";
import { explorerAccountQrPath, normalizeExplorerAccountQr } from "../src/explorerAccountQr.js";
import { accountQrResponse, accountQrVectors } from "./fixtures/explorerAccountQr.js";

test("account QR paths and metadata agree with all Rust symbols", () => {
  const named = { sora: 753, test: 369, dev: 0 };
  for (const { literal, sentinel, version, width, modules } of accountQrVectors.symbols) {
    const prefix = named[sentinel] ?? Number(sentinel.slice(1));
    const total = width + 8;
    const path = modules.map((row, y) => {
      const bits = Buffer.from(row, "hex");
      return Array.from({ length: width }, (_, x) =>
        bits[x >> 3] & (128 >> (x % 8)) ? `M${x + 4},${y + 4}h1v1h-1z` : "").join("");
    }).join("");
    const svg = accountQrResponse.svg.replace(/viewBox="[^"]*"/u, `viewBox="0 0 ${total} ${total}"`)
      .replace(/<path d="[^"]*"/u, `<path d="${path}"`);
    const response = {
      ...accountQrResponse, literal, canonical_id: literal, network_prefix: prefix, qr_version: version, svg,
    };
    assert.equal(explorerAccountQrPath(literal), `/v1/explorer/accounts/${encodeURIComponent(literal)}/qr`);
    assert.equal(normalizeExplorerAccountQr(response, literal, prefix).svg, svg);
    assert.throws(() => normalizeExplorerAccountQr({ ...response, network_prefix: prefix ^ 1 }, literal));
  }
});

test("account QR rejects noncanonical paths and incorrect SVG layouts", () => {
  const { literal, svg } = accountQrResponse;
  for (const invalid of [literal.normalize("NFKC"), literal.slice(0, -1), literal + "1", "alice@public"]) {
    assert.throws(() => explorerAccountQrPath(invalid), /accountId/);
  }
  for (const invalid of [
    svg.replace("M4,4", "M3,4"), svg.replace("M4,4", "M4,4h1v1h-1zM4,4"),
    svg.replace("h1v1", "h2v1"), svg.replace("</svg>", "<rect/></svg>"),
  ]) {
    assert.throws(() => normalizeExplorerAccountQr({ ...accountQrResponse, svg: invalid }, literal), /svg/);
  }
});
