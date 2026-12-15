import assert from "node:assert/strict";
import { test } from "node:test";
import { ml_dsa65 } from "@noble/post-quantum/ml-dsa.js";
import { AccountIdBytes } from "../src/accountIdCommitment.js";
import { inspectToriiAccountIdentityViaNativeTransport } from "../src/nativeAccountInspection.js";
import { NetworkId } from "../src/networkId.js";
import { encodeStockAdmissionV1, gameHashLiteralV1 } from "../src/game.js";

const key = n => ml_dsa65.keygen(Buffer.alloc(32, n)).publicKey;
const bindings = {
  baseUrl: "https://torii.example",
  networkId: NetworkId.fromBytes(Buffer.alloc(32, 1)),
  sessionId: gameHashLiteralV1(Buffer.alloc(32, 3)),
};
async function entrant(i, spendingKey = key(i)) {
  const account = "test-" + i;
  const account_id_hex = "0x" + Buffer.from(AccountIdBytes.singleKey("ml-dsa", spendingKey).bytes).toString("hex");
  const nativeIdentity = await inspectToriiAccountIdentityViaNativeTransport({
    baseUrl: bindings.baseUrl, networkId: bindings.networkId, accountId: account,
  }, async ({ body }) => ({
    ...JSON.parse(body), kind: "single_key", account_id_hex,
    curve_id: 2, algorithm: "ml-dsa", controller: { status: "absent" },
  }));
  return { nativeIdentity, account, car: i, inputKeyHex: Buffer.from(key(i + 5)).toString("hex") };
}

test("Stock browser admission binds inspected accounts in slot order with separate gameplay keys", async () => {
  const entrants = [await entrant(1), await entrant(2)];
  const encode = changes => encodeStockAdmissionV1({ ...bindings, entrants, ...changes });
  const result = encode();
  assert.equal(result.admissionBytes.length, 8005);
  assert.equal(result.rosterHash, "hash:92D85AC01B4D7B08BDB02AD45CE621722E731904D7EB715555DA806B18D4CE73#8096");
  assert.notEqual(encode({ entrants: [...entrants].reverse() }).rosterHash, result.rosterHash);
  const other = encode({ sessionId: gameHashLiteralV1(Buffer.alloc(32, 5)) });
  assert.notEqual(other.rosterHash, result.rosterHash);
  assert.deepEqual(other.admissionBytes, result.admissionBytes);
  assert.throws(() => encode({ networkId: NetworkId.fromBytes(Buffer.alloc(32, 7)) }));
  assert.throws(() => encode({ baseUrl: "https://other.invalid" }));
  assert.throws(() => encode({ entrants: [entrants[0]] }));
  const alias = await entrant(3, key(1));
  assert.throws(() => encode({ entrants: [entrants[0], alias] }));
  for (const override of [{ car: 6 }, { inputKeyHex: "00".repeat(1952) },
    { inputKeyHex: entrants[1].inputKeyHex }, { inputKeyHex: Buffer.from(key(2)).toString("hex") },
    { nativeIdentity: { ...entrants[0].nativeIdentity } }, { nativeIdentity: entrants[1].nativeIdentity }]) {
    assert.throws(() => encode({ entrants: [{ ...entrants[0], ...override }, entrants[1]] }));
  }
});
