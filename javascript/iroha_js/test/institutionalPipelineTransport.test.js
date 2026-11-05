import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import test from "node:test";
import {NetworkId} from "../src/networkId.js";
import {ToriiBrowserClient} from "../src/toriiBrowserClient.js";

const fixture = name => JSON.parse(readFileSync(new URL("./fixtures/" + name, import.meta.url)));
const originals = fixture("institutionalSignedOriginalV1.json");
const native = new Map(fixture("institutionalPipelineWireHashesV1.json").vectors.map(r => [r.id, r]));
const origin = "https://torii.example.invalid";
const route = "/v1/pipeline/transactions";
function request(record) {
  const vector = native.get(record.serviceFile + ":" + record.operation);
  const constraints = {...record.constraints, networkId: NetworkId.parse(record.constraints.networkId)};
  for (const key of ["termsNativeBytes", "cancellationNativeBytes"]) {
    if (key in constraints) constraints[key] = Buffer.from(constraints[key], "base64");
  }
  return {
    operation: record.operation, constraints, signedNativeBytes: Buffer.from(record.signed, "base64"),
    payloadBytes: Buffer.from(record.payload, "base64"), pipelineHashHex: vector.pipelineHashHex,
    signedNativeSha256Hex: vector.signedNativeSha256, method: "POST", path: route, toriiOrigin: origin,
  };
}
function client(req, fetchImpl) {
  return new ToriiBrowserClient(origin, {networkId:req.constraints.networkId, networkPrefix:369, fetchImpl});
}
for (const record of originals) {
  test("submits the native versioned wire for " + record.serviceFile + ":" + record.operation, async () => {
    const req = request(record);
    let calls = 0;
    const api = client(req, async (url, init) => {
      calls++;
      assert.equal(url, origin + route);
      assert.equal(init.method, "POST");
      assert.equal(init.redirect, "error");
      assert.equal(init.credentials, "omit");
      assert.equal(init.headers["Content-Type"], "application/x-norito");
      const expected = native.get(record.serviceFile + ":" + record.operation);
      assert.equal(createHash("sha256").update(init.body).digest("hex"), expected.versionedWireSha256);
      return new Response(null, {status:202, headers:{"x-iroha-entrypoint-hash":expected.pipelineHashHex}});
    });
    // These public hooks must not redirect custody bytes away from the constructor's endpoint.
    api._url = api._json = () => { throw new Error("public redirect hook called"); };
    assert.deepEqual(await api.submitVerifiedInstitutionalTransactionV1(req), {status:202,pipelineHashHex:req.pipelineHashHex});
    assert.equal(calls, 1);
  });
}

test("rejects unauthenticated, crossed and malformed inputs before fetch", async () => {
  const member = request(originals[0]);
  const cancel = request(originals.find(r => r.operation === "cancel_approve"));
  let called = 0, getterCalls = 0;
  const api = client(member, () => { called++; throw new Error("unexpected fetch"); });
  const badGetter = {...member};
  Object.defineProperty(badGetter, "payloadBytes", {enumerable:true,get(){ getterCalls++; }});
  const badNested = {...member.constraints};
  Object.defineProperty(badNested, "signingPublicKey", {enumerable:true,get(){ getterCalls++; }});
  const changed = overrides => ({...member, ...overrides});
  const invalid = [
    Object.create(member), badGetter, changed({constraints:badNested}), changed({unsupported:true}),
    changed({path:route+"/"}), changed({method:"GET"}), changed({toriiOrigin:"https://different.example"}),
    changed({signedNativeSha256Hex:"1".repeat(64)}), changed({pipelineHashHex:"1".repeat(64)}),
    changed({payloadBytes:Buffer.alloc(10)}), changed({signedNativeBytes:Buffer.concat([Buffer.of(1),member.signedNativeBytes.subarray(40)])}),
    changed({constraints:{...member.constraints,networkPrefix:370}}),
    changed({constraints:{...member.constraints,networkId:NetworkId.fromBytes(new Uint8Array(32).fill(3))}}),
    changed({constraints:{...member.constraints,signingPublicKey:"11".repeat(32)}}),
    changed({constraints:{...member.constraints,termsNativeBytes:Buffer.of(1)}}), changed({operation:"propose"}),
    {...cancel, operation:"cancel_propose"}, {...cancel, constraints:{...cancel.constraints,cancellationNativeBytes:Buffer.of(1)}},
    changed({signal:AbortSignal.abort()}), changed({signal:{get aborted(){ getterCalls++; return false; }}}),
  ];
  for (const input of invalid) await assert.rejects(api.submitVerifiedInstitutionalTransactionV1(input));
  assert.equal(getterCalls, 0);
  assert.equal(called, 0);
});

test("only returns an exposed, exactly matching native admission hash", async () => {
  const req = request(originals[0]);
  const send = res => client(req, async () => res).submitVerifiedInstitutionalTransactionV1(req);
  assert.deepEqual(await send(new Response(null, {status:202})), {status:202,pipelineHashHex:null});
  const bad = name => new Response(null, {status:202, headers:{[name]:"1".repeat(64)}});
  for (const name of ["x-iroha-entrypoint-hash","x-iroha-signed-transaction-hash"]) await assert.rejects(send(bad(name)));
  await assert.rejects(send(Response.json({}, {status:202})));
  await assert.rejects(send(Response.json({entrypoint_hash:"1".repeat(64)}, {
    status:202, headers:{"x-iroha-entrypoint-hash":req.pipelineHashHex},
  })));
  await assert.rejects(send(new Response(null, {status:202, headers:{"content-length":"1"}})));
  const redirected = new Response(null, {status:202});
  Object.defineProperty(redirected, "redirected", {value:true});
  await assert.rejects(send(redirected));
  const wrongUrl = new Response(null, {status:202});
  Object.defineProperty(wrongUrl, "url", {value:"https://elsewhere.example/v1/pipeline/transactions"});
  await assert.rejects(send(wrongUrl));
  await assert.rejects(send(new Response(null, {status:200})));
});
