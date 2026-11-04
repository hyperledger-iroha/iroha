import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";

// Use an independently committed native golden so even fixture setup works
// without a Node native binding in this checkout.
const fixture = Object.fromEntries(
  readFileSync(new URL("../../../fixtures/norito_rpc/iroha_compact_hash_vector.properties", import.meta.url), "utf8")
    .trim().split(/\r?\n/u).map((line) => {
      const separator = line.indexOf("=");
      return [line.slice(0, separator), line.slice(separator + 1)];
    }),
);
const signedOriginal = Buffer.from(fixture["versioned.base64"], "base64");
const nativeUrl = new URL("../src/native.js", import.meta.url).href;
const browserUrl = new URL("../src/native.browser.js", import.meta.url).href;
const codecUrl = new URL("../src/transactionCodec.js", import.meta.url).href;
const browserHook = `
  import { registerHooks } from "node:module";
  registerHooks({ resolve(specifier, context, nextResolve) {
    const resolved = nextResolve(specifier, context);
    return resolved.url === ${JSON.stringify(nativeUrl)}
      ? { ...resolved, url: ${JSON.stringify(browserUrl)} } : resolved;
  }});
`;

function admitInBrowser(signedTransaction) {
  const script = `
    const { browserSignedTransactionHashHex } = await import(${JSON.stringify(codecUrl)});
    const bytes = Uint8Array.from(Buffer.from(${JSON.stringify(signedTransaction.toString("base64"))}, "base64"));
    try {
      process.stdout.write(JSON.stringify({ hashHex: browserSignedTransactionHashHex(bytes, 753) }));
    } catch (error) {
      process.stdout.write(JSON.stringify({ code: error.code, error: error.message }));
    }
  `;
  const child = spawnSync(process.execPath, [
    "--import", `data:text/javascript,${encodeURIComponent(browserHook)}`,
    "--input-type=module", "--eval", script,
  ], { encoding: "utf8" });
  assert.equal(child.status, 0, child.stderr);
  return JSON.parse(child.stdout);
}

// Decode only lengths in the known golden; returned slices share its storage.
function field(bytes, offset) {
  let length = 0;
  let shift = 0;
  let byte;
  do {
    byte = bytes[offset++];
    length += (byte & 0x7f) * 2 ** shift;
    shift += 7;
    assert.ok(shift <= 35);
  } while (byte & 0x80);
  assert.ok(offset + length <= bytes.length);
  return { value: bytes.subarray(offset, offset + length), next: offset + length };
}

function withAuthorityKey(key) {
  assert.equal(key.length, 32);
  const signed = Buffer.from(signedOriginal);
  const bare = signed.subarray(1);
  const signature = field(bare, 0);
  const payload = field(bare, signature.next).value;
  const domain = field(payload, 0);
  const authority = field(payload, domain.next).value;
  assert.equal(authority.readUInt32LE(0), 0);
  const controller = field(authority, 4).value;
  assert.equal(controller.readBigUInt64LE(0), 33n);
  const algorithm = field(controller, 8);
  assert.deepEqual(algorithm.value, Buffer.of(0));
  let offset = algorithm.next;
  for (const byte of key) {
    const item = field(controller, offset);
    assert.equal(item.value.length, 1);
    item.value[0] = byte;
    offset = item.next;
  }
  assert.equal(offset, controller.length);
  return signed;
}

test("browser admission hashes the native signed original with the native codec unavailable", () => {
  assert.deepEqual(admitInBrowser(signedOriginal), { hashHex: fixture["canonical.hash"] });
});

for (const [label, keyHex, reason] of [
  ["small-order", "01" + "00".repeat(31), /small-order/u],
  ["noncanonical", "ee" + "ff".repeat(30) + "7f", /canonical/u],
  ["invalid compressed", "02".repeat(32), /compressed/u],
  ["mixed-torsion", "6aebc0b955ce4a2f1344029986b775e6ea5c40f93f1112b86ec51678eb9dc0fb", /prime-order/u],
]) {
  test(`browser admission rejects ${label} authority keys without the native codec`, () => {
    const result = admitInBrowser(withAuthorityKey(Buffer.from(keyHex, "hex")));
    assert.equal(result.code, "malformed_signed_transaction");
    assert.match(result.error, /invalid Ed25519 key/u);
    assert.match(result.error, reason);
    assert.doesNotMatch(result.error, /Native binding|browser_unavailable/u);
  });
}
