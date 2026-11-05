import assert from "node:assert/strict";
import test from "node:test";
import {readFileSync} from "node:fs";
import {createHash} from "node:crypto";
import {registerHooks} from "node:module";
import {crc64Xz} from "../src/crc64Xz.js";

const native = new URL("../src/native.js",import.meta.url).href;
registerHooks({resolve(specifier,context,resolve) {
  const result = resolve(specifier,context);
  return result.url === native ? {...result,url:new URL("../src/native.browser.js",import.meta.url).href} : result;
}});
const {NetworkId} = await import("../src/networkId.js");
const {inspectInstitutionalRetainedPendingProposalV1:inspect, inspectInstitutionalCommitmentPreimagesV1:verifyCommitment} = await import("../src/public/transactionCodec.js");
const raw = readFileSync(new URL("./fixtures/institutional-actions-cold-recovery-coherent7.json",import.meta.url));
assert.equal(createHash("sha256").update(raw).digest("hex"),"4e395954c611e7d67fdec48a66b7801f8e5a7ff8dd7bc80ac1ac7ef9d1ea63ff");
const fixture = JSON.parse(raw);
const bytes = s => Buffer.from(s,"base64");
const sample = fixture.cases[0].carrier;
const proposalIdHex = "f01c8ce7c93bb836ae84370227317cd48d529856a413c202ffe0233cec134e07";
const termsHashHex = "32f67922b9f4daf6e05148d397aefa414ba99692e3aa42d6a024ffab806cad07";
const networkId = NetworkId.parse("hash:CD12A7909B05743A58C0D9F6B1E3B7368F5CAF834AECE38F0499AA7521F84D23#E4DF");
const actor = "511c34a1a2cb521df16bb246b8de8e7997ce235c7e76b22a3d7503a24819dd8a";
const maker = "d54207da194977dcf46adbfec2bc2e75b52d5a8a42184fedfdc00024f0e3e8da";
const options = {networkId,proposalIdHex,termsHashHex,termsNativeBytes:bytes(sample.terms_native_base64)};
const original = bytes(sample.original_proposal_native_base64);
const read = (frame=original, overrides={})=>inspect(frame,{...options,...overrides});

// Test-only navigation through captured canonical fields. No signing input is created.
function fields(input) {
  let offset=0;
  const output=[];
  while (offset<input.length) {
    let length=0,shift=0;
    for (;;) {
      assert.ok(offset<input.length);
      const byte=input[offset++];
      length+=(byte&127)*2**shift;
      if (!(byte&128)) break;
      shift+=7;
    }
    assert.ok(offset+length<=input.length);
    output.push(input.subarray(offset,offset+length)); offset+=length;
  }
  return output;
}
function repair(frame) {
  frame.writeBigUInt64LE(BigInt(frame.length-40),23);
  frame.writeBigUInt64LE(crc64Xz(frame.subarray(40)),31);
  return frame;
}
function mutate(i,edit) {
  const frame=Buffer.from(original);
  edit(fields(frame.subarray(40))[i]);
  return repair(frame);
}

for (const row of fixture.cases) test(row.operation+" retains complete pending institutional original in unsigned and signed custody",()=>{
  for (const source of [row.carrier,row.signed_recovery]) {
    const v=inspect(bytes(source.original_proposal_native_base64),{...options,termsNativeBytes:bytes(source.terms_native_base64)});
    assert.equal(v.status,"pending"); assert.equal(v.proposalIdHex,proposalIdHex); assert.equal(v.termsHashHex,termsHashHex);
    assert.equal(v.proposalNonceHex,"09".repeat(32)); assert.equal(v.proposerPublicKeyHex,maker); assert.deepEqual(v.approvals,[maker]);
    assert.deepEqual(v.originalSpec,{signatories:[{publicKeyHex:actor,weight:1},{publicKeyHex:maker,weight:1}],quorum:2,transactionTtlMs:"86400000"});
    assert.equal(v.proposedAtMs,"1793451601000"); assert.equal(v.proposalExpiresAtMs,"1793538001000");
    assert.equal(v.terms.payerAccountArchiveHex.length,358); assert.ok(Object.isFrozen(v.approvals));
  }
});
for (const [name, index, edit, error] of [
  ["schema",0,b=>b.writeUInt16LE(2),/unsupported retained proposal schema/],
  ["original occurrence",1,b=>{b[0]^=1},/selected proposal id differs/],
  ["nonce width",2,b=>{b[0]=2},/one byte/],
  ["zero nonce",2,b=>{for(let i=1;i<b.length;i+=2)b[i]=0},/nonzero/],
  ["retained spec fingerprint",4,b=>{b[b.length-1]^=1},/registered spec differs/],
  ["terms commitment",5,b=>{b[0]^=1},/terms hash differs/],
  ["maker controller",6,b=>{b[0]=2},/single-key/],
  ["unmarked original transaction hash",7,b=>{b[b.length-1]&=254},/Iroha hash/],
  ["expired maker time",8,b=>b.writeBigUInt64LE(1793538001001n),/native terms window/],
  ["original spec TTL",9,b=>b.writeBigUInt64LE(1793538001001n),/lifetime differs/],
  ["missing maker approval",10,b=>{
    const a=fields(b.subarray(8))[0];
    const k=fields(a.subarray(4))[0];
    const replacement=Buffer.from(actor,"hex");
    for(let i=0;i<32;i++) k[11+2*i]=replacement[i];
  },/missing original maker/],
  ["executed status",11,b=>b.writeUInt32LE(1),/must be pending/],
  ["unknown status",11,b=>b.writeUInt32LE(4),/must be pending/],
]) test("reject checksum-correct substituted "+name,()=>assert.throws(()=>read(mutate(index,edit)),error));

test("closed byte extents, exact magic, separately retained terms and bounded intrinsic geometry",()=>{
  const high=Buffer.from(original); high[0]|=128;
  assert.throws(()=>read(high),/NRT0/);
  assert.throws(()=>read(repair(Buffer.concat([original,Buffer.of(0)]))),/trailing bytes/);
  const badTerms=Buffer.from(options.termsNativeBytes);badTerms[badTerms.length-1]^=1;
  assert.throws(()=>read(original,{termsNativeBytes:repair(badTerms)}),/terms differ/);
  assert.throws(()=>read(original,{extra:true}),/not supported/);
  const padded=Buffer.concat([Buffer.of(0,0),original,Buffer.of(0)]);
  assert.equal(read(new DataView(padded.buffer,padded.byteOffset+2,original.length)).proposalNonceHex,"09".repeat(32));
  assert.throws(()=>read(new Uint8Array(new SharedArrayBuffer(original.length))),/ordinary ArrayBuffer/);
  assert.throws(()=>read(original,{termsNativeBytes:new SharedArrayBuffer(options.termsNativeBytes.length)}),/ordinary ArrayBuffer/);
  const large=new Uint8Array(65537);Object.defineProperty(large,"byteLength",{value:original.length});
  assert.throws(()=>read(large),/65536/);
});
test("separate occurrence reader rejects changed nonce from a checksum-correct original",()=>{
  const v=read(mutate(2,b=>{b[1]^=1}));
  const constraints={operation:"approve",networkId,payerAccountArchiveHex:v.terms.payerAccountArchiveHex,
    institutionalProposalIdHex:v.proposalIdHex,institutionalProposalNonceHex:v.proposalNonceHex};
  const frames={institutionalOccurrenceFrame:bytes(sample.commitment_preimages.institutional_occurrence_frame_base64),
    cancellationOccurrenceFrame:null,cancellationInstructionsFrame:null};
  assert.throws(()=>verifyCommitment(frames,constraints),/nonce differs/);
  assert.equal(verifyCommitment(frames,{...constraints,institutionalProposalNonceHex:read().proposalNonceHex}).institutionalProposalIdHex,proposalIdHex);
});
