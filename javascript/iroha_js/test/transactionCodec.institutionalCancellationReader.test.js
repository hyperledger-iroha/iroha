import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { registerHooks } from 'node:module';
const sdk=new URL('../src/',import.meta.url);
const candidate=new URL('public/transactionCodec.js',sdk);
registerHooks({resolve(specifier,context,next){
  const result=next(specifier,context);
  return result.url===new URL('native.js',sdk).href?{...result,url:new URL('native.browser.js',sdk).href}:result;
}});
const codec=await import(candidate);
const {NetworkId}=await import(new URL('networkId.js',sdk));
const {crc64Xz}=await import(new URL('crc64Xz.js',sdk));
const raw=readFileSync(new URL('./fixtures/institutional_checker_native_vectors_v1.json',import.meta.url));
assert.equal(createHash('sha256').update(raw).digest('hex'),'c18bb4e51c7fbd9d30303e386030f862d4085d00061eb03d1c7b396b1179909c');
const native=JSON.parse(raw);
// Fixed geometry belongs only to this exact SHA-pinned native test capture.
const layout={wrapper:{soleCancel:{frameOffset:217,frameLength:287},decoded:{nonceHex:'06'.repeat(32)}},cases:[
  {operation:'cancel_propose',custom:{frameOffset:169,frameLength:906,jsonLayers:[null,null,{offset:215}]}},
  {operation:'cancel_approve',custom:{frameOffset:169,frameLength:442,jsonLayers:[null,null,{offset:215}]}},
]};
const wrapper=Buffer.from(native.cancellation_response.cancellation.native_base64,'base64');
const expected={networkId:NetworkId.parse(native.original_response.observation.network_id),
  payerAccountArchiveHex:wrapper.subarray(259,438).toString('hex'),
  proposalIdHex:native.original_response.proposal.proposal_id,termsHashHex:native.original_response.proposal.terms_hash,
  cancellationProposalIdHex:native.cancellation_response.cancellation.proposal_id};
const keys={cancel_propose:'d54207da194977dcf46adbfec2bc2e75b52d5a8a42184fedfdc00024f0e3e8da',cancel_approve:'511c34a1a2cb521df16bb246b8de8e7997ce235c7e76b22a3d7503a24819dd8a'};
function args(row){return {...expected,networkPrefix:753,operation:row.operation,signingPublicKey:keys[row.operation],payerAccountId:native.original_response.observation.account_id,
  instructionsHashHex:row.cancellation.instructions_hash_hex,...(row.operation==='cancel_propose'?{wrapperNonceHex:layout.wrapper.decoded.nonceHex}:{cancellationNativeBytes:wrapper})};}
function read(row,options=args(row),payload=Buffer.from(row.payload_base64,'base64')){return codec.inspectInstitutionalCancellationTransactionOriginalV1(payload,options);}
function crc(bytes,start=0,length=bytes.length){const frame=bytes.subarray(start,start+length);frame.writeBigUInt64LE(crc64Xz(frame.subarray(40)),31);}
test('actual native wrapper binds exact target and retains original bytes without authority claim',()=>{
  const value=codec.inspectInstitutionalCancellationWrapperV1(wrapper,expected);
  assert.equal(value.status,'structural-only');assert.deepEqual(value.nativeBytes,wrapper);
  assert.equal(value.proposalNonceHex,layout.wrapper.decoded.nonceHex);assert.equal(value.proposalIdHex,expected.cancellationProposalIdHex);
  assert.equal(value.transactionTtlMs,'86400000');assert.equal(value.target.termsHashHex,expected.termsHashHex);
  assert.equal(value.approvals.length,1);assert.equal(value.unresolvedNativeJoins.length,4);
});
for(const row of native.cases.filter(row=>row.operation.startsWith('cancel_'))){
  test(`actual ${row.operation} binary original matches native hashes and exact selected wrapper`,()=>{
    const value=read(row);assert.equal(value.status,'structural-only');assert.equal(value.operation.kind,row.operation);
    assert.equal(value.signingMessageHex,row.signing_message_hex);assert.equal(value.pipelineHashHex,row.pipeline_hash_hex);
    assert.equal(value.expiresAtMs,row.expires_at_ms);assert.equal(value.transactionNonce,'7');
    assert.deepEqual(value.payloadBytes,Buffer.from(row.payload_base64,'base64'));
  });
  for(const [name,change] of [
    ['wrong signer',value=>value.signingPublicKey='01'.repeat(32)],
    ['wrong network',value=>value.networkId=NetworkId.fromBytes(Buffer.from('13'.repeat(32),'hex'))],
    ['wrong terms',value=>value.termsHashHex='13'.repeat(32)],
    ['wrong selected payer',value=>value.payerAccountId+='x'],
    ['unknown constraint',value=>value.extra=true],
    ['wrong operation',value=>value.operation='approve'],
  ])test(`${row.operation} rejects ${name}`,()=>{const options=args(row);change(options);assert.throws(()=>read(row,options));});
  const geometry=layout.cases.find(value=>value.operation===row.operation).custom;
  for(const [name,mutate] of [
    ['custom schema',bytes=>bytes[geometry.frameOffset+6]^=1],
    ['custom flags',bytes=>bytes[geometry.frameOffset+39]=0],
    ['custom CRC',bytes=>bytes[geometry.frameOffset+31]^=1],
    ['unknown JSON shape',bytes=>{const from=geometry.jsonLayers[2].offset;const needle=bytes.indexOf(Buffer.from('"account"'),from);Buffer.from('"unknown"').copy(bytes,needle);crc(bytes,geometry.frameOffset,geometry.frameLength);}],
  ])test(`${row.operation} rejects ${name}`,()=>{const payload=Buffer.from(row.payload_base64,'base64');mutate(payload);assert.throws(()=>read(row,args(row),payload));});
}
for(const [name,mutate] of [
  ['wrapper schema',bytes=>bytes[6]^=1],['wrapper flags',bytes=>bytes[39]=0],['wrapper CRC',bytes=>bytes[31]^=1],
  ['zero original nonce',bytes=>{bytes.fill(0,75,107);crc(bytes);}],
  ['changed occurrence',bytes=>{bytes[109]^=1;crc(bytes);}],
  ['zero TTL',bytes=>{bytes.fill(0,144,152);crc(bytes);}],
  ['zero instruction count',bytes=>{bytes.writeBigUInt64LE(0n,154);crc(bytes);}],
  ['extra instruction count',bytes=>{bytes.writeBigUInt64LE(2n,154);crc(bytes);}],
  ['changed exact target',bytes=>{bytes[439]^=1;crc(bytes,layout.wrapper.soleCancel.frameOffset,layout.wrapper.soleCancel.frameLength);crc(bytes);}],
  ['nonpositive lifetime',bytes=>{bytes.writeBigUInt64LE(0n,514);crc(bytes);}],
  ['zero original approvals',bytes=>{bytes.writeBigUInt64LE(0n,523);crc(bytes);}],
])test(`wrapper rejects ${name}`,()=>{const changed=Buffer.from(wrapper);mutate(changed);assert.throws(()=>codec.inspectInstitutionalCancellationWrapperV1(changed,expected));});
test('wrapper rejects wrong expected target, trailing bytes and oversized input',()=>{
  assert.throws(()=>codec.inspectInstitutionalCancellationWrapperV1(wrapper,{...expected,proposalIdHex:'13'.repeat(32)}));
  assert.throws(()=>codec.inspectInstitutionalCancellationWrapperV1(Buffer.concat([wrapper,Buffer.of(0)]),expected));
  assert.throws(()=>codec.inspectInstitutionalCancellationWrapperV1(Buffer.alloc(65537),expected));
});
test('propose nonce and approve occurrence/fingerprint are exact independent bindings',()=>{
  const propose=native.cases.find(row=>row.operation==='cancel_propose');assert.throws(()=>read(propose,{...args(propose),wrapperNonceHex:'15'.repeat(32)}));
  const approve=native.cases.find(row=>row.operation==='cancel_approve');
  assert.throws(()=>read(approve,{...args(approve),cancellationProposalIdHex:'15'.repeat(32)}));
  assert.throws(()=>read(approve,{...args(approve),instructionsHashHex:'15'.repeat(32)}));
  assert.throws(()=>read(approve,{...args(approve),cancellationNativeBytes:undefined}));
});
test('native NetworkId marker is mandatory for both independent pin and wrapper bytes',()=>{
  const even=expected.networkId.toBytes();even[31]&=0xfe;
  assert.throws(()=>NetworkId.fromBytes(even),/marker/);
  const changed=Buffer.from(wrapper);changed[72]&=0xfe;crc(changed);
  assert.throws(()=>codec.inspectInstitutionalCancellationWrapperV1(changed,expected),/Iroha/);
});

// This newer capture carries actual test-key action envelopes at prefix 369.
// Retained test-key signatures are checked below with no financial authority claim.
const actionRaw=readFileSync(new URL('./fixtures/institutional_action_admission_native_capture_v1.json',import.meta.url));
assert.equal(createHash('sha256').update(actionRaw).digest('hex'),'e6b61ba829eba83cdce3c39f4fae7bd66642152a6c4a3e621ecdf81e5765d04c');
for(const row of JSON.parse(actionRaw).cases.filter(row=>row.operation.startsWith('cancel_'))){
  test(`actual prefix-369 action ${row.operation} unsigned original matches native hashes`,()=>{
    const p=row.carrier.receipt.payload,request=p.request;
    assert.equal(p.chain_discriminant,'369');
    const value=codec.inspectInstitutionalCancellationTransactionOriginalV1(Buffer.from(row.carrier.payload_base64,'base64'),{
      networkId:NetworkId.parse(p.network_id),networkPrefix:369,signingPublicKey:p.owner.context.actorPublicKeyHex,
      payerAccountArchiveHex:expected.payerAccountArchiveHex,payerAccountId:request.payer_account_id,
      proposalIdHex:request.proposal_id_hex,termsHashHex:request.terms_hash_hex,operation:row.operation,
      cancellationProposalIdHex:p.cancellation_proposal_id,instructionsHashHex:p.cancellation_instructions_hash_hex,
      ...(row.operation==='cancel_propose'?{wrapperNonceHex:request.cancellation_proposal_nonce_hex}:{cancellationNativeBytes:Buffer.from(row.carrier.cancellation_wrapper_native_base64,'base64')}),
    });
    assert.equal(value.status,'structural-only');assert.equal(value.signingMessageHex,p.signing_message_hex);
    assert.equal(value.pipelineHashHex,p.pipeline_hash_hex);assert.equal(value.creationTimeMs,p.issued_at_ms);assert.equal(value.expiresAtMs,p.expires_at_ms);
  });
}

// Mutations below are rejection inputs only. No signing or native encoding API.
function fields(buffer,start=0,end=buffer.length){const out=[];let offset=start;
  while(offset<end){const prefix=offset;let length=0n,shift=0n,b;
    do{assert.ok(offset<end);b=buffer[offset++];length|=BigInt(b&127)<<shift;shift+=7n;assert.ok(shift<=70n);}while(b&128);
    const field={prefix,start:offset,end:offset+Number(length)};assert.ok(field.end<=end);out.push(field);offset=field.end;
  }assert.equal(offset,end);return out;
}
function signatureByteSpans(signed){const sig=fields(signed,40)[0],value=fields(signed,sig.start,sig.end)[0];
  assert.equal(signed.readBigUInt64LE(value.start),64n);const spans=fields(signed,value.start+8,value.end);assert.equal(spans.length,64);return spans;
}
function signedSample(row){const p=row.carrier.receipt.payload,request=p.request;
  return {row,p,payload:Buffer.from(row.carrier.payload_base64,'base64'),signed:Buffer.from(row.signed_recovery.signed_transaction_base64,'base64'),
    constraints:{networkId:NetworkId.parse(p.network_id),networkPrefix:369,signingPublicKey:p.owner.context.actorPublicKeyHex,
      payerAccountArchiveHex:expected.payerAccountArchiveHex,payerAccountId:request.payer_account_id,
      proposalIdHex:request.proposal_id_hex,termsHashHex:request.terms_hash_hex,operation:row.operation,
      cancellationProposalIdHex:p.cancellation_proposal_id,instructionsHashHex:p.cancellation_instructions_hash_hex,
      ...(row.operation==='cancel_propose'?{wrapperNonceHex:request.cancellation_proposal_nonce_hex}:{cancellationNativeBytes:Buffer.from(row.carrier.cancellation_wrapper_native_base64,'base64')}),
    }};
}
const signedSamples=JSON.parse(actionRaw).cases.filter(row=>row.operation.startsWith('cancel_')).map(signedSample);
const inspectSigned=codec.inspectInstitutionalCancellationSignedOriginalV1;
for(const sample of signedSamples){const {row,p,payload,signed,constraints}=sample,name=row.operation;
  test(`${name}: genuine native signed recovery retains exact payload, signature and unresolved joins`,()=>{
    const result=inspectSigned(signed,payload,constraints);
    assert.equal(result.status,'structural-only');assert.equal(result.signatureValid,true);
    assert.deepEqual(result.payloadBytes,payload);assert.deepEqual(result.signedNativeBytes,signed);
    assert.equal(result.signingMessageHex,p.signing_message_hex);assert.equal(result.pipelineHashHex,p.pipeline_hash_hex);
    assert.equal(result.authorityPublicKeyHex,p.owner.context.actorPublicKeyHex);
    assert.equal(result.operation.kind,name);assert.equal(result.unresolvedNativeJoins.length,4);
    assert.ok(Object.isFrozen(result));assert.ok(Object.isFrozen(result.operation));assert.ok(Object.isFrozen(result.unresolvedNativeJoins));
    result.payloadBytes[0]^=1;result.signedNativeBytes[0]^=1;
    assert.notDeepEqual(result.payloadBytes,payload);assert.notDeepEqual(result.signedNativeBytes,signed);
    assert.equal(inspectSigned(signed,payload,constraints).signatureValid,true);
  });
  for(const [label,mutate,fix] of [
    ['wrong schema',b=>b[6]^=1,false],['wrong magic',b=>b[0]^=1,false],
    ['wrong frame flags',b=>b[39]=0,false],['wrong CRC',b=>b[31]^=1,false],
    ['signature bit mutation with repaired CRC',b=>b[signatureByteSpans(b)[0].start]^=1,true],
    ['noncanonical signature scalar with repaired CRC',b=>b[signatureByteSpans(b)[63].start]|=0x80,true],
    ['present multisig signatures with repaired CRC',b=>b[fields(b,40)[2].start]=1,true],
  ])test(`${name}: signed recovery rejects ${label}`,()=>{const changed=Buffer.from(signed);mutate(changed);if(fix)crc(changed);assert.throws(()=>inspectSigned(changed,payload,constraints));});
  test(`${name}: signed recovery rejects changed exact retained payload`,()=>{
    const retained=Buffer.from(payload);retained[0]^=1;assert.throws(()=>inspectSigned(signed,retained,constraints),/differs from retained/);
  });
  test(`${name}: signed recovery rejects valid but independently wrong selected signer`,()=>{
    const other=Object.values(keys).find(key=>key!==constraints.signingPublicKey);assert.ok(other);assert.throws(()=>inspectSigned(signed,payload,{...constraints,signingPublicKey:other}),/selected key/);
  });
  test(`${name}: signed recovery has no operation or version-wire fallback`,()=>{
    assert.throws(()=>inspectSigned(signed,payload,{...constraints,operation:'approve'}),/explicit/);
    assert.throws(()=>codec.inspectInstitutionalSignedOriginalV1(signed,payload,{networkId:constraints.networkId,networkPrefix:369,signingPublicKey:constraints.signingPublicKey,termsNativeBytes:Buffer.from(row.carrier.terms_native_base64,'base64')}),/quorum reader/);
    assert.throws(()=>inspectSigned(Buffer.concat([Buffer.of(1),signed.subarray(40)]),payload,constraints),/NRT0/);
  });
  test(`${name}: signed recovery rejects trailing, truncated and oversized inputs`,()=>{
    for(const changed of [Buffer.concat([signed,Buffer.of(0)]),signed.subarray(0,signed.length-1),Buffer.alloc(262145)])assert.throws(()=>inspectSigned(changed,payload,constraints));
    assert.throws(()=>inspectSigned(signed,Buffer.alloc(262145),constraints));
  });
  test(`${name}: valid changed payload cannot reuse retained signature after repaired frame CRC`,()=>{
    const changedPayload=Buffer.from(payload),nonce=fields(changedPayload)[5];
    // Canonical Option<NonZeroU32> still decodes, but the old signature must fail.
    const scalar=fields(changedPayload,nonce.start+1,nonce.end)[0];changedPayload[scalar.start]^=1;
    const unsigned=codec.inspectInstitutionalCancellationTransactionOriginalV1(changedPayload,constraints);
    assert.notEqual(unsigned.transactionNonce,'7');
    const changedSigned=Buffer.from(signed),embedded=fields(changedSigned,40)[1];
    changedPayload.copy(changedSigned,embedded.start);crc(changedSigned);
    assert.throws(()=>inspectSigned(changedSigned,changedPayload,constraints),/signature/i);
  });
  test(`${name}: constraint getters are refused without executing them`,()=>{
    let reads=0;const invalid={...constraints};Object.defineProperty(invalid,'signingPublicKey',{enumerable:true,get(){reads++;return constraints.signingPublicKey;}});
    assert.throws(()=>inspectSigned(signed,payload,invalid));assert.equal(reads,0);
  });
}
test('signed cancellation cannot substitute the other exact original or a direct approval',()=>{
  const [a,b]=signedSamples;assert.throws(()=>inspectSigned(a.signed,b.payload,a.constraints));
  const direct=JSON.parse(actionRaw).cases.find(row=>row.operation==='approve');
  assert.throws(()=>inspectSigned(Buffer.from(direct.signed_recovery.signed_transaction_base64,'base64'),Buffer.from(direct.carrier.payload_base64,'base64'),{...a.constraints,signingPublicKey:direct.carrier.receipt.payload.owner.context.actorPublicKeyHex}),/native multisig wrapper/);
});
