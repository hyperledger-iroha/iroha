// Independent read-only qualification. Helpers below mutate captured bytes only;
// they are deliberately test-local and never produce application signing inputs.
import assert from 'node:assert/strict';
import test from 'node:test';
import { registerHooks } from 'node:module';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';

const root = new URL('../src/',import.meta.url);
let shimLoads=0;
registerHooks({resolve(specifier,context,next){const result=next(specifier,context);
  if(result.url===new URL('native.js',root).href){shimLoads++;return {...result,url:new URL('native.browser.js',root).href};}
  return result;
}});
const sdk=await import(new URL('public/transactionCodec.js',root));
const {NetworkId}=await import(new URL('networkId.js',root));
const inspect=sdk.inspectInstitutionalTransactionOriginalV1;
const inspectSigned=sdk.inspectInstitutionalSignedOriginalV1;
const sha=bytes=>createHash('sha256').update(bytes).digest('hex');
const rawMaker=readFileSync(new URL('./fixtures/institutional_maker_admission_native_capture_v1.json',import.meta.url));
const rawActions=readFileSync(new URL('./fixtures/institutional_action_admission_native_capture_v1.json',import.meta.url));
assert.equal(sha(rawMaker),'5d78a1306f0c38b55abc08eb3dda00ac7550f7642452e9df20652132017590a5');
assert.equal(sha(rawActions),'e6b61ba829eba83cdce3c39f4fae7bd66642152a6c4a3e621ecdf81e5765d04c');
const maker=JSON.parse(rawMaker),actions=JSON.parse(rawActions);
const approve=actions.cases.find(x=>x.operation==='approve');
const decode=s=>Buffer.from(s,'base64');
const samples=[['maker',maker],['approve',approve]].map(([name,entry])=>{
  const p=entry.carrier.receipt.payload;
  return {name,entry,p,payload:decode(entry.carrier.payload_base64),terms:decode(entry.carrier.terms_native_base64),signed:decode(entry.signed_recovery.signed_transaction_base64),
    constraints:{networkId:NetworkId.parse(p.network_id),networkPrefix:Number(p.chain_discriminant),signingPublicKey:p.owner.context.actorPublicKeyHex,termsNativeBytes:decode(entry.carrier.terms_native_base64)}};
});

// Independent compact field offsets, and independent CRC64-XZ implementation.
function fields(buffer,start=0,end=buffer.length){const out=[];let offset=start;
  while(offset<end){const prefix=offset;let length=0n,shift=0n,b;
    do{assert.ok(offset<end);b=buffer[offset++];length|=BigInt(b&127)<<shift;shift+=7n;assert.ok(shift<=70n);}while(b&128);
    const field={prefix,start:offset,end:offset+Number(length)};assert.ok(field.end<=end);out.push(field);offset=field.end;
  }assert.equal(offset,end);return out;
}
function compact(n){const bytes=[];do{let b=n&127;n=Math.floor(n/128);if(n)b|=128;bytes.push(b);}while(n);return Buffer.from(bytes);}
function field(value){return Buffer.concat([compact(value.length),value]);}
function replace(buffer,span,value){return Buffer.concat([buffer.subarray(0,span.prefix),field(value),buffer.subarray(span.end)]);}
function u64(value){const b=Buffer.alloc(8);b.writeBigUInt64LE(BigInt(value));return b;}
function crc64(bytes){let value=0xffffffffffffffffn;
  for(const byte of bytes){value^=BigInt(byte);for(let i=0;i<8;i++)value=(value>>1n)^((value&1n)?0xc96c5795d7870f42n:0n);}
  return value^0xffffffffffffffffn;
}
function fixFrameCrc(bytes){const b=Buffer.from(bytes);b.writeBigUInt64LE(crc64(b.subarray(40)),31);return b;}
function changeFrame(bytes,mutate){const b=Buffer.from(bytes);mutate(b);return fixFrameCrc(b);}
function parts(payload){const top=fields(payload);assert.equal(top.length,9);return top;}
function instructionFrameSpan(payload){
  const top=parts(payload),ex=top[3];assert.equal(payload.readUInt32LE(ex.start),0);
  const instructions=fields(payload,ex.start+4,ex.end)[0];assert.equal(payload.readBigUInt64LE(instructions.start),1n);
  const instruction=fields(payload,instructions.start+8,instructions.end)[0];
  const box=fields(payload,instruction.start,instruction.end),container=box[1];
  const n=Number(payload.readBigUInt64LE(container.start));const start=container.start+8;
  assert.equal(start+n,container.end);return {start,end:container.end};
}
function mutateInstruction(payload,mutator){const b=Buffer.from(payload),span=instructionFrameSpan(b);
  const frame=changeFrame(b.subarray(span.start,span.end),mutator);frame.copy(b,span.start);return b;
}
function mutateSignedPayload(sample,mutated){const signed=Buffer.from(sample.signed),spans=fields(signed,40);
  assert.equal(spans[1].end-spans[1].start,mutated.length);mutated.copy(signed,spans[1].start);return fixFrameCrc(signed);
}
function signatureByteSpans(signed){const sig=fields(signed,40)[0],payload=fields(signed,sig.start,sig.end)[0];
  assert.equal(signed.readBigUInt64LE(payload.start),64n);const spans=fields(signed,payload.start+8,payload.end);assert.equal(spans.length,64);return spans;
}
function rejection(fn,pattern){assert.throws(fn,error=>{
  assert.equal(error.name,'BrowserTransactionCodecError');
  if(pattern)assert.match(error.message,pattern);return true;
});}

test('native-unavailable browser shim is the only native module used',()=>{assert.ok(shimLoads>0);});
test('independent CRC64-XZ agrees with genuine native frame headers',()=>{
  for(const sample of samples)for(const frame of [sample.terms,sample.signed]){
    assert.equal(frame.subarray(0,4).toString(),'NRT0');assert.equal(frame.readBigUInt64LE(23),BigInt(frame.length-40));assert.equal(frame.readBigUInt64LE(31),crc64(frame.subarray(40)));
  }
});
for(const sample of samples){
  const {name,p,payload,terms,signed,constraints}=sample;
  test(`${name}: native original matches independently signed receipt coordinates`,()=>{
    const result=inspect(payload,constraints);
    assert.equal(result.authorityPublicKeyHex,p.owner.context.actorPublicKeyHex);
    assert.equal(result.networkIdHex,p.network_id.slice(5,69).toLowerCase());
    assert.equal(result.transactionNonce,'7');assert.equal(result.creationTimeMs,p.issued_at_ms);assert.equal(result.expiresAtMs,p.expires_at_ms);
    assert.equal(result.ttlMs,'60000');assert.equal(result.signingMessageHex,p.signing_message_hex);assert.equal(result.pipelineHashHex,p.pipeline_hash_hex);
    assert.equal(result.operation.kind,name==='maker'?'propose':'approve');
    assert.equal(result.operation.termsHashHex,name==='maker'?p.terms_hash_hex:p.request.terms_hash_hex);
    if(name==='maker')assert.equal(result.operation.proposalNonceHex,p.proposal_nonce_hex);
    else assert.equal(result.operation.proposalIdHex,p.request.proposal_id_hex);
    assert.equal(result.operation.terms.principalMinorUnits,'100');assert.equal(result.operation.terms.feeMinorUnits,'10');
    assert.equal(result.operation.terms.sourceAssetArchiveHex,result.operation.terms.feeSourceAssetArchiveHex);
    assert.equal(result.executionFee.payer.kind,'authority');assert.equal(result.executionFee.payer.accountArchiveHex,result.authorityAccountArchiveHex);
    assert.deepEqual(result.executionFee.chargeLimits,[]);assert.equal(result.executionFee.gasLimit,null);
    assert.ok(Object.isFrozen(result));assert.ok(Object.isFrozen(result.operation));assert.ok(Object.isFrozen(result.operation.terms));
  });
  test(`${name}: genuine canonical NRT0 signed recovery verifies retained payload and strict signature`,()=>{
    const result=inspectSigned(signed,payload,constraints);assert.equal(result.signatureValid,true);assert.deepEqual(result.payloadBytes,payload);assert.deepEqual(result.signedNativeBytes,signed);
    assert.equal(result.signingMessageHex,p.signing_message_hex);assert.equal(result.pipelineHashHex,p.pipeline_hash_hex);
  });
  test(`${name}: input and output byte arrays are detached`,()=>{
    const input=Buffer.from(payload),result=inspect(input,constraints);input[0]^=1;assert.deepEqual(result.payloadBytes,payload);
    result.payloadBytes[0]^=1;assert.deepEqual(inspect(payload,constraints).payloadBytes,payload);
  });
  for(const [caseName,mutate]of[
    ['nonce absent',()=>replace(payload,parts(payload)[5],Buffer.of(0))],
    ['nonce zero',()=>{const b=Buffer.from(payload),n=parts(b)[5];b.fill(0,n.start+2,n.end);return b;}],
    ['nonce invalid option',()=>{const b=Buffer.from(payload);b[parts(b)[5].start]=2;return b;}],
    ['TTL absent',()=>replace(payload,parts(payload)[4],Buffer.of(0))],
    ['TTL zero',()=>{const b=Buffer.from(payload),n=parts(b)[4];b.fill(0,n.start+2,n.end);return b;}],
    ['expiry overflow',()=>{const b=Buffer.from(payload);b.writeBigUInt64LE(0xffffffffffffffffn,parts(b)[2].start);return b;}],
    ['noncanonical compact length',()=>Buffer.concat([Buffer.of(payload[0]|128,0),payload.subarray(1)])],
    ['payload trailing byte',()=>Buffer.concat([payload,Buffer.of(0)])],
    ['payload truncated byte',()=>payload.subarray(0,-1)],
    ['attachments present',()=>replace(payload,parts(payload)[8],Buffer.of(1))],
    ['metadata truncated count',()=>replace(payload,parts(payload)[7],u64(1))],
  ])test(`${name}: rejects ${caseName}`,()=>rejection(()=>inspect(mutate(),constraints)));
  test(`${name}: valid changed nonce is exposed and breaks original signed recovery`,()=>{
    const b=Buffer.from(payload);b.writeUInt32LE(8,parts(b)[5].start+2);
    const result=inspect(b,constraints);assert.equal(result.transactionNonce,'8');assert.notEqual(result.signingMessageHex,p.signing_message_hex);assert.notEqual(result.pipelineHashHex,p.pipeline_hash_hex);
    rejection(()=>inspectSigned(signed,b,constraints),/retained payload/);
    rejection(()=>inspectSigned(mutateSignedPayload(sample,b),b,constraints),/signature/i);
  });
  test(`${name}: nonempty canonical metadata is refused`,()=>{
    const key=field(Buffer.from('memo')),json=field(field(Buffer.from('true'))),entry=field(Buffer.concat([field(key),field(json)]));
    const b=replace(payload,parts(payload)[7],Buffer.concat([u64(1),entry]));
    rejection(()=>inspect(b,constraints),/metadata must be empty/);
  });
  test(`${name}: wrong independent network rejects`,()=>{
    const other=samples.find(s=>s.name!==name);rejection(()=>inspect(payload,{...constraints,networkId:other.constraints.networkId}),/network/);
  });
  test(`${name}: wrong independent signer rejects`,()=>{
    const other=samples.find(s=>s.name!==name);rejection(()=>inspect(payload,{...constraints,signingPublicKey:other.constraints.signingPublicKey}),/signer/);
  });
  test(`${name}: zero/short signing key refuses`,()=>{
    for(const key of ['00'.repeat(32),'11'.repeat(31)])assert.throws(()=>inspect(payload,{...constraints,signingPublicKey:key}));
  });
  for(const missing of ['networkId','networkPrefix','signingPublicKey','termsNativeBytes'])test(`${name}: required constraint ${missing} cannot be omitted`,()=>{
    const c={...constraints};delete c[missing];assert.throws(()=>inspect(payload,c));
  });
  test(`${name}: unknown constraint is rejected`,()=>rejection(()=>inspect(payload,{...constraints,policyTrusted:true})));
  test(`${name}: null standalone native terms is rejected`,()=>rejection(()=>inspect(payload,{...constraints,termsNativeBytes:null})));
  for(const frameType of ['terms','signed'])for(const [mutation,mutate]of[
    ['magic',b=>b[0]^=1],['schema',b=>b[6]^=1],['major version',b=>b[4]=1],['reserved',b=>b[22]=1],['flags',b=>b[39]=0],
    ['CRC',b=>b[31]^=1],['short extent',b=>b.writeBigUInt64LE(b.readBigUInt64LE(23)-1n,23)],
    ['long extent',b=>b.writeBigUInt64LE(b.readBigUInt64LE(23)+1n,23)],
    ['unbounded extent',b=>b.writeBigUInt64LE(0xffffffffffffffffn,23)],
  ])test(`${name}: ${frameType} frame rejects ${mutation}`,()=>{
    const b=Buffer.from(frameType==='terms'?terms:signed);mutate(b);
    rejection(()=>frameType==='terms'?inspect(payload,{...constraints,termsNativeBytes:b}):inspectSigned(b,payload,constraints));
  });
  for(const frameType of ['terms','signed'])for(const mutation of ['truncated','trailing'])test(`${name}: ${frameType} ${mutation} bytes rejected`,()=>{
    const original=frameType==='terms'?terms:signed,b=mutation==='truncated'?original.subarray(0,-1):Buffer.concat([original,Buffer.of(0)]);
    rejection(()=>frameType==='terms'?inspect(payload,{...constraints,termsNativeBytes:b}):inspectSigned(b,payload,constraints));
  });
  test(`${name}: required native terms mutation with corrected CRC is rejected`,()=>{
    const b=changeFrame(terms,t=>{const spans=fields(t,40);t.writeBigUInt64LE(101n,spans[9].start);});
    assert.equal(b.readBigUInt64LE(31),crc64(b.subarray(40)));
    rejection(()=>inspect(payload,{...constraints,termsNativeBytes:b}),/terms/);
  });
  test(`${name}: embedded instruction schema mutation with corrected CRC is rejected`,()=>{
    const b=mutateInstruction(payload,frame=>frame[6]^=1);rejection(()=>inspect(b,constraints),/schema/);
  });
  test(`${name}: embedded instruction CRC mutation is rejected`,()=>{
    const b=Buffer.from(payload);b[instructionFrameSpan(b).start+31]^=1;rejection(()=>inspect(b,constraints),/CRC/);
  });
  test(`${name}: signed signature mutation with corrected frame CRC is rejected`,()=>{
    const b=changeFrame(signed,s=>{s[signatureByteSpans(s)[0].start]^=1;});
    assert.equal(b.readBigUInt64LE(31),crc64(b.subarray(40)));rejection(()=>inspectSigned(b,payload,constraints),/signature/i);
  });
  test(`${name}: invalid all-zero signature cannot hide behind a valid CRC`,()=>{
    const b=changeFrame(signed,s=>{for(const span of signatureByteSpans(s))s[span.start]=0;});
    rejection(()=>inspectSigned(b,payload,constraints),/signature/i);
  });
  test(`${name}: exact retained payload cannot be replaced by another actual native original`,()=>{
    rejection(()=>inspectSigned(signed,samples.find(s=>s.name!==name).payload,constraints),/retained payload/);
  });
  test(`${name}: unexpected multisig signatures cannot enter single-member recovery`,()=>{
    const b=changeFrame(signed,s=>{const span=fields(s,40)[2];s[span.start]=1;});rejection(()=>inspectSigned(b,payload,constraints),/single member signature/);
  });
  test(`${name}: canonical wire-v1 byte prefix is not an NRT0 frame fallback`,()=>{
    rejection(()=>inspectSigned(Buffer.concat([Buffer.of(1),signed.subarray(40)]),payload,constraints),/NRT0/);
  });
  test(`${name}: 256 KiB ceilings apply before reading payload, terms and signed original`,()=>{
    const huge=Buffer.alloc(262145);rejection(()=>inspect(huge,constraints));rejection(()=>inspect(payload,{...constraints,termsNativeBytes:huge}));rejection(()=>inspectSigned(huge,payload,constraints));
  });
}
test('maker: zero proposal nonce is rejected even with corrected instruction CRC',()=>{
  const sample=samples[0],b=mutateInstruction(sample.payload,frame=>{const nonce=fields(frame,40)[0];frame.fill(0,nonce.start,nonce.end);});rejection(()=>inspect(b,sample.constraints),/proposal nonce/);
});
test('maker: embedded native terms mutation cannot replace separately retained exact terms',()=>{
  const sample=samples[0],b=mutateInstruction(sample.payload,frame=>{const term=fields(frame,40)[1],principal=fields(frame,term.start,term.end)[9];frame.writeBigUInt64LE(101n,principal.start);});rejection(()=>inspect(b,sample.constraints),/terms differ/);
});
test('maker: semantically invalid native terms fail even when embedded and framed bytes agree',()=>{
  const sample=samples[0],terms=changeFrame(sample.terms,frame=>{frame.writeBigUInt64LE(0n,fields(frame,40)[9].start);});
  const b=mutateInstruction(sample.payload,frame=>{const term=fields(frame,40)[1],principal=fields(frame,term.start,term.end)[9];frame.writeBigUInt64LE(0n,principal.start);});
  rejection(()=>inspect(b,{...sample.constraints,termsNativeBytes:terms}),/positive/);
});
test('maker: changed valid proposal nonce is exposed but cannot verify the old signature',()=>{
  const sample=samples[0],b=mutateInstruction(sample.payload,frame=>{frame[fields(frame,40)[0].start]^=1;});
  const result=inspect(b,sample.constraints);assert.notEqual(result.operation.proposalNonceHex,sample.p.proposal_nonce_hex);
  rejection(()=>inspectSigned(mutateSignedPayload(sample,b),b,sample.constraints),/signature/i);
});
test('approve: changed terms hash with corrected instruction CRC cannot bind retained terms',()=>{
  const sample=samples[1],b=mutateInstruction(sample.payload,frame=>{frame[fields(frame,40)[2].start]^=1;});rejection(()=>inspect(b,sample.constraints),/retained native terms/);
});
test('approve: changed payer archive cannot bind separately retained terms',()=>{
  const sample=samples[1],b=mutateInstruction(sample.payload,frame=>{const payer=fields(frame,40)[0];frame[payer.end-1]^=1;});assert.throws(()=>inspect(b,sample.constraints));
});
test('quorum cancellation native originals are refused by maker/approval reader',()=>{
  for(const entry of actions.cases.filter(x=>x.operation!=='approve')){
    const p=entry.carrier.receipt.payload;rejection(()=>inspect(decode(entry.carrier.payload_base64),{networkId:NetworkId.parse(p.network_id),networkPrefix:Number(p.chain_discriminant),signingPublicKey:p.owner.context.actorPublicKeyHex,termsNativeBytes:decode(entry.carrier.terms_native_base64)}),/cancellation requires its quorum reader/);
  }
});
test('direct native cancellation instruction cannot enter the member maker/approval reader',()=>{
  const vectors=JSON.parse(readFileSync(new URL('./fixtures/institutional_payment_native_vectors_v1.json',import.meta.url)));
  const cancel=vectors.vectors.find(x=>x.name==='CancelInstitutionalPaymentV1');
  assert.equal(cancel.standalone_member_signature,false);
  // Negative substitution only: native-captured cancel archive replaces one
  // member instruction; no financial or signed input is manufactured here.
  const executable=Buffer.concat([Buffer.alloc(4),field(Buffer.concat([u64(1),field(Buffer.from(cancel.instruction_archive_hex,'hex'))]))]);
  const sample=samples[1],changed=replace(sample.payload,parts(sample.payload)[3],executable);
  rejection(()=>inspect(changed,sample.constraints),/cancellation requires its quorum reader/);
});
