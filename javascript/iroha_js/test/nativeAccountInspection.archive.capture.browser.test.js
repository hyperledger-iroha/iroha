// Requires the successful native owner capture. No frame is encoded in positives.
import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { browser } from './helpers/nativeAccountInspectionBrowserBundle.js';

const raw=readFileSync(new URL('./fixtures/native_account_inspection_archive_capture_v1.json',import.meta.url));
const CAPTURE_SHA256='36d1edcc9951a690f12117819ee40cce9544feb83f2c223e38d519a63b093260';
assert.equal(createHash('sha256').update(raw).digest('hex'),CAPTURE_SHA256);
const capture=JSON.parse(raw);
assert.equal(capture.schema,'iroha.account_inspection.archive_capture.v1');
const BASE='https://torii.example.test/proxy';
const rows=[['single',capture.single],['multisig',capture.multisig]];
const decode=row=>Buffer.from(row.account_id_norito_base64,'base64');
const binding=row=>({accountId:row.account_id,networkId:browser.NetworkId.parse(row.network_id),baseUrl:BASE});
function withCapturedEntropy(row,action){
  const previous=Object.getOwnPropertyDescriptor(globalThis,'crypto');let calls=0;
  const values=[Buffer.from(row.request_id.replaceAll('-',''),'hex'),Buffer.from(row.nonce,'hex')];
  Object.defineProperty(globalThis,'crypto',{configurable:true,value:{getRandomValues(value){const source=values[calls++];assert.ok(source);assert.equal(source.length,value.length);value.set(source);return value;}}});
  return Promise.resolve().then(action).finally(()=>{Object.defineProperty(globalThis,'crypto',previous);assert.equal(calls,2);});
}
async function inspect(row,change){
  return withCapturedEntropy(row,()=>browser.inspectToriiAccountIdentityViaNativeTransport(binding(row),async({requestId,body})=>{
    const request=JSON.parse(body);
    assert.equal(requestId,row.request_id);assert.equal(request.nonce,row.nonce);assert.equal(request.account_id,row.account_id);assert.equal(request.network_id,row.network_id);
    const value=structuredClone(row);if(change)change(value);return value;
  }));
}
for(const [name,row] of rows){
  test(`${name}: exact native capture issues opaque identity and joins only its copied bare account bytes`,async()=>{
    const identity=await inspect(row),selected=binding(row),frame=decode(row),bare=frame.subarray(40);
    assert.ok(Object.isFrozen(identity));assert.deepEqual(Object.keys(identity),['accountId','networkId','baseUrl']);
    assert.equal(browser.requireToriiNativeAccountArchiveMatch(identity,selected,bare),true);
    const retained=browser.requireToriiNativeIdentity(identity,selected);
    assert.deepEqual(Object.keys(retained),['accountId','networkId','baseUrl','canonicalHex','controller']);
    assert.equal(retained.canonicalHex,row.canonical_hex);
    assert.equal(retained.controller.kind,name);assert.ok(Object.isFrozen(retained));assert.ok(Object.isFrozen(retained.controller));
    frame.fill(0);assert.equal(browser.requireToriiNativeAccountArchiveMatch(identity,selected,decode(row).subarray(40)),true);
    assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(identity,selected,bare),/differs/);
    assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(identity,selected,decode(row)),/differs/);
    assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(identity,selected,Buffer.from(row.canonical_hex.slice(2),'hex')),/differs/);
  });
  test(`${name}: caller snapshots and public handle properties cannot mint or alter identity`,async()=>{
    let response;const identity=await inspect(row,value=>{response=value;});
    response.account_id_norito_base64='changed';response.controller.kind='changed';response.account_id='changed';
    const selected=binding(row),bare=decode(row).subarray(40);
    assert.equal(browser.requireToriiNativeAccountArchiveMatch(identity,selected,bare),true);
    for(const fake of [{...identity},Object.freeze({...identity}),JSON.parse(JSON.stringify(identity)),structuredClone(identity),new Proxy(identity,{}),Object.assign(Object.create(null),identity)]) {
      assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(fake,selected,bare),/exact account, network and Torii URL/);
    }
    assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch({...identity,accountArchive:bare},selected,bare));
  });
  test(`${name}: exact account, branded network, HTTPS origin and path are mandatory`,async()=>{
    const identity=await inspect(row),selected=binding(row),bare=decode(row).subarray(40);
    for(const altered of [
      {...selected,accountId:selected.accountId+'x'},
      {...selected,networkId:browser.NetworkId.fromBytes(new Uint8Array(32).fill(0x33))},
      {...selected,networkId:selected.networkId.toString()},
      ...['https://foreign.example/proxy','https://torii.example.test/other','https://torii.example.test:444/proxy','http://torii.example.test/proxy','https://user@torii.example.test/proxy','https://torii.example.test/proxy?q=1','https://torii.example.test/proxy#x'].map(baseUrl=>({...selected,baseUrl})),
    ])assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(identity,altered,bare));
  });
  test(`${name}: mismatched exact archive and oversized or non-byte substitutes fail`,async()=>{
    const identity=await inspect(row),selected=binding(row),bare=decode(row).subarray(40);
    const changed=Buffer.from(bare);changed[changed.length-1]^=1;
    for(const value of [changed,new Uint8Array(),new Uint8Array(4097),{...bare},bare.toString('hex'),Array.from(bare),new DataView(bare.buffer)])assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(identity,selected,value));
    const other=rows.find(([kind])=>kind!==name)[1];assert.throws(()=>browser.requireToriiNativeAccountArchiveMatch(identity,selected,decode(other).subarray(40)),/differs/);
    let reads=0;const input=Uint8Array.from(bare);
    for(const field of ['buffer','byteOffset','byteLength',Symbol.iterator])Object.defineProperty(input,field,{get(){reads++;throw new Error('caller getter');}});
    assert.equal(browser.requireToriiNativeAccountArchiveMatch(identity,selected,input),true);assert.equal(reads,0);
  });
  for(const field of ['version','network_id','request_id','nonce','account_id'])test(`${name}: native response ${field} is bound to the exact request`,async()=>{
    await assert.rejects(inspect(row,value=>{value[field]=field==='version'?2:'changed';}),/request binding/);
  });
  for(const field of Object.keys(row))test(`${name}: missing required ${field} fails`,async()=>{
    await assert.rejects(inspect(row,value=>{delete value[field];}),/unexpected fields/);
  });
  test(`${name}: predecessor DTO, own extras, symbols and accessor fields are refused without reads`,async()=>{
    for(const change of [value=>{delete value.account_id_norito_base64;},value=>{value.extra=true;},value=>Object.defineProperty(value,'hidden',{value:1}),value=>{value[Symbol('extra')]=1;},value=>Object.setPrototypeOf(value,{foreign:true})])await assert.rejects(inspect(row,change));
    let reads=0;
    for(const field of Object.keys(row))await assert.rejects(inspect(row,value=>Object.defineProperty(value,field,{get(){reads++;return row[field];}})));
    await assert.rejects(inspect(row,value=>Object.defineProperty(value.controller,'kind',{get(){reads++;return row.controller.kind;}})));
    assert.equal(reads,0);
  });
  const frameChanges=[
    ['magic',b=>b[0]^=1],['major version',b=>b[4]^=1],['minor version',b=>b[5]^=1],['current AccountId schema',b=>b[6]^=1],
    ['reserved byte',b=>b[22]=1],['payload length',b=>b[23]^=1],['CRC',b=>b[31]^=1],['canonical flags',b=>b[39]^=1],['payload mutation',b=>b[b.length-1]^=1],
  ];
  for(const [label,change] of frameChanges)test(`${name}: frame ${label} mutation fails`,async()=>{
    await assert.rejects(inspect(row,value=>{const b=decode(value);change(b);value.account_id_norito_base64=b.toString('base64');}));
  });
  test(`${name}: empty, truncated, trailing, oversize and noncanonical base64 frames fail`,async()=>{
    const frame=decode(row);
    for(const encoded of ['',null,frame.subarray(0,39).toString('base64'),frame.subarray(0,-1).toString('base64'),Buffer.concat([frame,Buffer.of(0)]).toString('base64'),Buffer.alloc(4097).toString('base64'),' '+row.account_id_norito_base64,row.account_id_norito_base64+'\n','____','AA=A',Buffer.from(row.canonical_hex.slice(2),'hex').toString('base64')])await assert.rejects(inspect(row,value=>{value.account_id_norito_base64=encoded;}));
  });
  test(`${name}: HTTP native inspection accepts genuine DTO within 16KiB and omits configured credentials`,async()=>{
    await withCapturedEntropy(row,async()=>{
      const selected=binding(row);let text=JSON.stringify(row);text+=' '.repeat(16384-Buffer.byteLength(text));assert.equal(Buffer.byteLength(text),16384);
      const client=new browser.ToriiBrowserClient(BASE,{networkId:selected.networkId,defaultHeaders:{Authorization:'must-not-send'},fetchImpl:async(url,init)=>{
        assert.equal(String(url),BASE+'/v1/accounts/inspect');assert.equal(new Headers(init.headers).has('authorization'),false);assert.equal(init.credentials,'omit');assert.equal(init.redirect,'error');assert.equal(init.cache,'no-store');
        return new Response(text,{headers:{'content-type':'application/json','content-length':'16384'}});
      }});
      const identity=await client.inspectAccountIdentity(row.account_id);
      assert.equal(browser.requireToriiNativeAccountArchiveMatch(identity,selected,decode(row).subarray(40)),true);
    });
  });
}
