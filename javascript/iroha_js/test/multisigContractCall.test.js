import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

// Exact source adapter tests with an explicit DATA native port. These tests do
// not authenticate the native callback codec, runtime schema or a deployment.
const source = await readFile(new URL("../src/multisigContractCall.js", import.meta.url), "utf8");
const prefixSource = await readFile(new URL("../src/networkPrefix.js", import.meta.url), "utf8");
const registry = globalThis[Symbol.for("iroha.multisig-call.contract-tests")] = new Map();
let serial = 0;
const moduleURL = (text) => `data:text/javascript;base64,${Buffer.from(text).toString("base64")}`;
async function adapter(binding, { failResolve = false } = {}) {
  const id = ++serial;
  registry.set(id, binding);
  const loader = `export const defaultNativeRuntime = Object.freeze({});
const binding = globalThis[Symbol.for("iroha.multisig-call.contract-tests")].get(${id});
export function resolveNativeRuntimeBinding(runtime) {
  if (runtime !== defaultNativeRuntime) throw new Error("injected authority");
  if (${failResolve}) throw new Error("unexpected native resolution");
  return binding;
}`;
  assert.equal(source.split('"./nativeRuntime.js"').length, 2);
  assert.equal(source.split('"./networkPrefix.js"').length, 2);
  const body = source.replace('"./nativeRuntime.js"', JSON.stringify(moduleURL(loader)))
    .replace('"./networkPrefix.js"', JSON.stringify(moduleURL(prefixSource)));
  try { return await import(moduleURL(body)); } finally { registry.delete(id); }
}
function input() {
  return {
    multisig_account_id: "DATA-native-validated-account",
    contract_address: "DATA-native-validated-address",
    contract_alias: "reviewed::universal",
    entrypoint: "finalize_mint_request",
    payload: { proposal_id: "case-1", nested: { value: 7 } },
    code_hash_hex: "a".repeat(64),
    creation_time_ms: 1,
  };
}

test("exact event payload and target pass unchanged to the native constructor", async () => {
  const calls = [];
  const output = { instructions: [{ native: "DATA" }], instructions_hash: "b".repeat(64), metadata: { exact: true } };
  const api = await adapter({ buildCanonicalMultisigContractCallJson(json, prefix) {
    calls.push([json, prefix]); return JSON.stringify(output);
  } });
  const body = input();
  assert.deepEqual(api.buildCanonicalMultisigContractCall(body, 369), output);
  assert.deepEqual(calls, [[JSON.stringify(body), 369]]);
  assert.deepEqual(body, input());
  assert.equal(Object.hasOwn(JSON.parse(calls[0][0]), "arguments_hex"), false);
});

test("retired arguments_hex is rejected even null, undefined or inherited", async () => {
  const api = await adapter({}, { failResolve: true });
  for (const value of [null, undefined, "", "00"]) {
    assert.throws(() => api.buildCanonicalMultisigContractCall({ ...input(), arguments_hex: value }, 369), /arguments_hex is removed/);
  }
  assert.throws(() => api.buildCanonicalMultisigContractCall(Object.assign(Object.create({ arguments_hex: null }), input()), 369), /arguments_hex is removed/);
  const getter = Object.defineProperty(input(), "arguments_hex", { get() { assert.fail("retired getter evaluated"); } });
  assert.throws(() => api.buildCanonicalMultisigContractCall(getter, 369), /arguments_hex is removed/);
});

test("toJSON cannot reintroduce fixed arguments or replace the input with a scalar", async () => {
  const api = await adapter({}, { failResolve: true });
  assert.throws(() => api.buildCanonicalMultisigContractCall({ ...input(), toJSON() { return { ...input(), arguments_hex: null }; } }, 369), /arguments_hex is removed/);
  for (const value of [null, "scalar", []]) {
    assert.throws(() => api.buildCanonicalMultisigContractCall({ toJSON() { return value; } }, 369), /input object required/);
  }
});

test("explicit network prefix and existing input bound remain required", async () => {
  const api = await adapter({}, { failResolve: true });
  for (const prefix of [undefined, "369", -1, 65536, 0.5]) {
    assert.throws(() => api.buildCanonicalMultisigContractCall(input(), prefix), /integer in 0..65535/);
  }
  for (const value of [null, "scalar", []]) {
    assert.throws(() => api.buildCanonicalMultisigContractCall(value, 369), /input object required/);
  }
  assert.throws(() => api.buildCanonicalMultisigContractCall({ ...input(), payload: { bytes: "x".repeat(4 * 1024 * 1024) } }, 369), /bounded exact/);
});

test("native unavailability and strict native schema failures are preserved", async () => {
  const missing = await adapter({});
  assert.throws(() => missing.buildCanonicalMultisigContractCall(input(), 369), /constructor is unavailable/);
  const sentinel = new Error("native schema/code hash/payload refusal");
  const refusing = await adapter({ buildCanonicalMultisigContractCallJson() { throw sentinel; } });
  assert.throws(() => refusing.buildCanonicalMultisigContractCall(input(), 369), (error) => error === sentinel);
});
